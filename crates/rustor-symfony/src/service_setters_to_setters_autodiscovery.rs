//! Turns the bare `$services->set(SomeClass::class)` calls of a Symfony PHP config into one `$services->load()` -
//! port of rector-symfony's ServiceSettersToSettersAutodiscoveryRector.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, remove_statements};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{ConfigClosure, class_constant_class, parse_statement, set_leading};
use rustor_base::rule::internal::tokens;

/// Replaces two or more `$services->set(SomeClass::class);` statements of a config closure with
/// `$services->load('App\Services\', __DIR__ . '/../src/Services/');` appended to the closure, the namespace being
/// the longest string the class names share and the directory the first class's, relative to the config. Every
/// class in that directory becomes a service.
///
/// The classes are read from the scanned project. Unlike Rector, the rule leaves the closure alone when a class is
/// not found, when the shared string is not the namespace of the first class, when a class sits outside the first
/// class's directory - load() would not register it - or when the calls do not share one variable holding the
/// services.
pub struct ServiceSettersToSettersAutodiscovery {
    collector: Arc<Collector>,
}

impl ServiceSettersToSettersAutodiscovery {
    /// Finds the class files among the collected declarations.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        ServiceSettersToSettersAutodiscovery { collector }
    }
}

/// The statements to drop from a config closure and the `load()` statement to append.
struct Plan {
    removed: HashSet<usize>,
    load: String,
    indentation: String,
}

struct ServiceSet {
    statement: usize,
    indentation: String,
    variable: String,
    class_name: String,
    file: PathBuf,
}

impl Rule for ServiceSettersToSettersAutodiscovery {
    fn name(&self) -> &'static str {
        "service-setters-to-setters-autodiscovery"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(config_path) = context.path.and_then(absolute) else {
            return false;
        };
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        inspect(root, &mut |node| {
            if let Some(config_closure) = ConfigClosure::new(node)
                && let Some(plan) = self.plan(&config_closure, &config_path)
            {
                plans.insert(node_address(node), plan);
            }
            true
        });
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.remove(&node_address(node)) else {
                return true;
            };
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            let (Some(statements), Some(mut load)) = (closure.stmts.as_mut(), parse_statement(arena, &plan.load))
            else {
                return true;
            };
            set_leading(
                arena,
                &mut load,
                tokens::whitespace(arena, &format!("\n{}", plan.indentation)),
            );
            remove_statements(arena, statements, &mut |statement| {
                plan.removed.contains(&node_address(statement))
            });
            statements.push(load);
            changed = true;
            true
        });
        changed
    }
}

impl ServiceSettersToSettersAutodiscovery {
    fn plan(&self, config_closure: &ConfigClosure<'_, '_>, config_path: &Path) -> Option<Plan> {
        let mut sets = Vec::new();
        for statement in config_closure.closure.stmts.iter().flatten() {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(expr @ Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
                continue;
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            if arguments.len() != 1 || !config_closure.is_service_set(expr) {
                continue;
            }
            let Node::Argument(argument) = &arguments[0] else {
                continue;
            };
            if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
                continue;
            }
            let Some(Node::ExprClassConstFetch(fetch)) = argument.expr.as_ref() else {
                continue;
            };
            // a set() Rector treats as bare but rustor cannot resolve to a class file leaves the closure alone, as
            // dropping it would unregister the service
            let class_name = class_constant_class(fetch)?;
            let (declared_name, file) = self.collector.class_file(&class_name)?;
            let Some(Node::ExprVariable(variable)) = call.var.as_ref() else {
                return None;
            };
            let variable = identifier_name(variable.name.as_ref())?;
            sets.push(ServiceSet {
                statement: node_address(statement),
                indentation: indentation(statement),
                variable: variable.to_string(),
                class_name: declared_name.to_string(),
                file: absolute(file)?,
            });
        }
        if sets.len() < 2 || sets.iter().any(|set| set.variable != sets[0].variable) {
            return None;
        }

        let class_names: Vec<&str> = sets.iter().map(|set| set.class_name.as_str()).collect();
        let shared_namespace = longest_common_substring(&class_names);
        let first = &sets[0];
        let namespace_end = first.class_name.rfind('\\').map_or(0, |index| index + 1);
        if shared_namespace != first.class_name[..namespace_end] || shared_namespace.is_empty() {
            return None;
        }
        let directory = first.file.parent()?;
        if !sets
            .iter()
            .all(|set| set.file.parent().is_some_and(|parent| parent.starts_with(directory)))
        {
            return None;
        }
        // "." for the config's own directory reads "./", as Symfony's makePathRelative() gives
        let relative_directory = format!("{}/", relative(config_path.parent()?, directory));
        let namespace = phpstring::encode(shared_namespace.as_bytes(), b'\'');
        let directory = phpstring::encode(format!("/{relative_directory}").as_bytes(), b'\'');
        Some(Plan {
            removed: sets.iter().map(|set| set.statement).collect(),
            load: format!(
                "{}->load({}, __DIR__ . {});",
                first.variable,
                String::from_utf8_lossy(&namespace),
                String::from_utf8_lossy(&directory)
            ),
            indentation: first.indentation.clone(),
        })
    }
}

/// The absolute path with `.` and `..` resolved lexically, as Go's filepath.Abs gives.
fn absolute(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in std::path::absolute(path).ok()?.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other),
        }
    }
    Some(normalized)
}

/// The path of target relative to base, both absolute, slash separated.
fn relative(base: &Path, target: &Path) -> String {
    let base: Vec<Component> = base.components().collect();
    let target: Vec<Component> = target.components().collect();
    let shared = base
        .iter()
        .zip(&target)
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts = vec!["..".to_string(); base.len() - shared];
    parts.extend(
        target[shared..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        return ".".to_string();
    }
    parts.join("/")
}

/// Folds rector-symfony's MinimalSharedStringSolver over the strings: the longest substring of the first two, its
/// earliest occurrence in the first, then of that and the next.
fn longest_common_substring(values: &[&str]) -> String {
    let mut shared = values[0].as_bytes().to_vec();
    for value in &values[1..] {
        shared = longest_common_substring_of_two(&shared, value.as_bytes()).to_vec();
    }
    String::from_utf8_lossy(&shared).into_owned()
}

fn longest_common_substring_of_two<'v>(first: &'v [u8], second: &[u8]) -> &'v [u8] {
    let mut previous = vec![0; second.len()];
    let mut current = vec![0; second.len()];
    let (mut longest_length, mut longest_start) = (0, 0);
    for (i, first_byte) in first.iter().enumerate() {
        for (j, second_byte) in second.iter().enumerate() {
            if first_byte != second_byte {
                current[j] = 0;
                continue;
            }
            current[j] = if i == 0 || j == 0 { 1 } else { previous[j - 1] + 1 };
            if current[j] > longest_length {
                longest_length = current[j];
                longest_start = i + 1 - current[j];
            }
        }
        std::mem::swap(&mut previous, &mut current);
    }
    &first[longest_start..longest_start + longest_length]
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use php_parser::ast::{Arena, Node};
    use php_parser::version::Version;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::{ServiceSettersToSettersAutodiscovery, longest_common_substring};
    use rustor_base::classsignature::Collector;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::with_root;

    const CONFIG_PATH: &str = "/project/config/services.php";

    const CLASS_FILES: &[(&str, &str)] = &[
        (
            "/project/src/Services/FirstService.php",
            r"<?php namespace App\Services; final class FirstService {}",
        ),
        (
            "/project/src/Services/SecondService.php",
            r"<?php namespace App\Services; final class SecondService {}",
        ),
        (
            "/project/src/Services/Mail/MailService.php",
            r"<?php namespace App\Services\Mail; final class MailService {}",
        ),
        (
            "/project/src/Other/OtherService.php",
            r"<?php namespace App\Other; final class OtherService {}",
        ),
        (
            "/project/src/Services/Fake/FirstHandler.php",
            r"<?php namespace App\Services; final class FirstHandler {}",
        ),
    ];

    fn apply_and_print(source: &str) -> String {
        let mut collector = Collector::new();
        for (path, class_source) in CLASS_FILES {
            with_root(class_source, |_, root| collector.collect_file(Path::new(path), root));
        }
        let rule = ServiceSettersToSettersAutodiscovery::with_collector(Arc::new(collector));

        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::for_path(&arena, &mut root, Path::new(CONFIG_PATH));
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "apply changed the tree but returned false");
        after
    }

    fn print(root: &Node<'_>) -> String {
        let mut printer = Printer::new(Vec::new());
        printer.print(root).expect("print");
        String::from_utf8(printer.into_inner()).expect("utf-8")
    }

    fn assert(source: &str, expected: &str) {
        let actual = apply_and_print(source);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn loads_the_shared_namespace_from_the_first_class_directory() {
        assert(
            r"<?php
use App\Services\FirstService;
use App\Services\Mail\MailService;
use App\Services\SecondService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(FirstService::class);
    $services->set('named', SecondService::class);
    $services->set(SecondService::class);
    $services->set(MailService::class);
};",
            r"<?php
use App\Services\FirstService;
use App\Services\Mail\MailService;
use App\Services\SecondService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set('named', SecondService::class);
    $services->load('App\Services\\', __DIR__ . '/../src/Services/');
};",
        );
    }

    #[test]
    fn leaves_a_sole_service_alone() {
        let source = r"<?php
use App\Services\FirstService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(FirstService::class);
};";
        assert(source, source);
    }

    #[test]
    fn leaves_classes_of_different_directories_alone() {
        let source = r"<?php
use App\Other\OtherService;
use App\Services\FirstService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(FirstService::class);
    $services->set(OtherService::class);
};";
        assert(source, source);
    }

    #[test]
    fn leaves_a_shared_string_that_is_no_namespace_alone() {
        let source = r"<?php
use App\Services\FirstHandler;
use App\Services\FirstService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(FirstHandler::class);
    $services->set(FirstService::class);
};";
        assert(source, source);
    }

    #[test]
    fn leaves_an_unknown_class_alone() {
        let source = r"<?php
use App\Services\FirstService;
use App\Services\SecondService;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set(FirstService::class);
    $services->set(SecondService::class);
    $services->set(\SplObjectStorage::class);
};";
        assert(source, source);
    }

    /// The cases come from rector-symfony's MinimalSharedStringSolverTest.
    #[test]
    fn longest_common_substring_matches_rector() {
        let cases: &[(&[&str], &str)] = &[
            (&["", ""], ""),
            (&["ABCDEF", "BCDE"], "BCDE"),
            (&["ABDE", "ACDF"], "A"),
            (&["ABCDEF", "JADFAFKDFBCDEHJDFG"], "BCDE"),
            (&["JAFAFKDBCEHJDF", "JDFAKDFCDEJDFG"], "JDF"),
            (&["ABC", "abc"], ""),
            (&["color", "Colour"], "olo"),
            (&["ABCDE", "EDCBA"], "A"),
            (&["EDCBA", "ABCDE"], "E"),
            (&["ABDCEF", "ABCDEF"], "AB"),
            (
                &[
                    "56789AB56789ABCDE56789ABCDE56789AB56789A123456789A",
                    "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF",
                ],
                "56789ABCDE",
            ),
            (&["ABDEGH3", "JKL3MN", "3OPQRST"], "3"),
            (&["ABABC", "BABCA", "ABCBA"], "ABC"),
        ];
        for (values, expected) in cases {
            assert_eq!(longest_common_substring(values), *expected, "{values:?}");
        }
    }
}
