//! Renames a string service id in a Symfony PHP config to its lowercased class - port of rector-symfony's
//! ServiceSetStringNameToClassNameRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::symfony::ConfigClosure;
use rustor_base::rule::internal::tokens;
use rustor_base::servicemap::ServiceMap;

/// Turns `$services->set('some_name', SomeClass::class)` into `$services->set('app\someclass', SomeClass::class)`,
/// so the service can be fetched by type. Every string in the config closure naming a service the container XML
/// registers is renamed, as long as no other service id shares its class. A service with no class is left alone,
/// where Rector would rename it to an empty string.
#[derive(Default)]
pub struct ServiceSetStringNameToClassName {
    service_map: Option<Arc<ServiceMap>>,
}

impl ServiceSetStringNameToClassName {
    /// Reads the service ids from the Symfony container; no map changes nothing.
    pub fn new(service_map: Option<Arc<ServiceMap>>) -> Self {
        ServiceSetStringNameToClassName { service_map }
    }

    /// Maps each service id to its class, for the classes only one service id is registered with.
    fn unique_service_classes(&self) -> HashMap<String, String> {
        let mut ids_by_class: HashMap<&str, Vec<&str>> = HashMap::new();
        for service in self.service_map.iter().flat_map(|map| map.services()) {
            ids_by_class.entry(&service.class).or_default().push(&service.id);
        }
        ids_by_class
            .into_iter()
            .filter(|(class, ids)| !class.is_empty() && ids.len() == 1)
            .map(|(class, ids)| {
                (
                    ids[0].to_string(),
                    class.strip_prefix('\\').unwrap_or(class).to_string(),
                )
            })
            .collect()
    }
}

impl Rule for ServiceSetStringNameToClassName {
    fn name(&self) -> &'static str {
        "service-set-string-name-to-class-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let class_by_id = self.unique_service_classes();
        if class_by_id.is_empty() {
            return false;
        }
        let mut renames: HashMap<usize, String> = HashMap::new();
        inspect(root, &mut |node| {
            let Some(config_closure) = ConfigClosure::new(node) else {
                return true;
            };
            for statement in config_closure.closure.stmts.iter().flatten() {
                inspect(statement, &mut |inner| {
                    if !matches!(inner, Node::ScalarString(_)) {
                        return true;
                    }
                    let Some(value) = string_value(inner).and_then(|value| String::from_utf8(value).ok()) else {
                        return true;
                    };
                    if let Some(class) = class_by_id.get(&value) {
                        renames.insert(node_address(inner), format!("'{}'", class.to_lowercase()));
                    }
                    true
                });
            }
            false
        });
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(renamed) = renames.get(&node_address(node)) else {
                return true;
            };
            if let Node::ScalarString(literal) = node {
                let text: &str = arena.alloc_str(renamed);
                literal.value = Some(text.as_bytes());
                changed = true;
                if let Some(token) = literal.string_tkn {
                    literal.string_tkn = Some(tokens::with_value(arena, token, renamed));
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::ServiceSetStringNameToClassName;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule_as;

    const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="http://symfony.com/schema/dic/services">
    <services>
        <service id="first_use" class="App\SharedType"></service>
        <service id="second_use" class="App\SharedType"></service>
        <service id="some_unique_name" class="App\UniqueType"></service>
        <service id="no_class"></service>
        <service id="excluded" class="App\ExcludedType">
            <tag name="container.excluded"/>
        </service>
    </services>
</container>"#;

    fn rule() -> ServiceSetStringNameToClassName {
        let service_map = ServiceMap::parse(CONTAINER_XML).expect("parse the container");
        ServiceSetStringNameToClassName::new(Some(Arc::new(service_map)))
    }

    fn assert(source: &str, expected: &str) {
        assert_rule_as(&rule(), Version::new(8, 4), source, expected);
    }

    #[test]
    fn renames_a_unique_service_id_to_its_lowercased_class() {
        assert(
            r#"<?php
use App\UniqueType;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set('some_unique_name', UniqueType::class);

    $services->alias('first_one', "some_unique_name");
};"#,
            r#"<?php
use App\UniqueType;
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();

    $services->set('app\uniquetype', UniqueType::class);

    $services->alias('first_one', 'app\uniquetype');
};"#,
        );
    }

    #[test]
    fn leaves_a_class_shared_by_several_service_ids() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $containerConfigurator->services()->set('first_use', App\SharedType::class);
};"#;
        assert(source, source);
    }

    #[test]
    fn leaves_an_excluded_service_and_one_with_no_class() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $services = $containerConfigurator->services();
    $services->set('excluded', App\ExcludedType::class);
    $services->set('no_class');
};"#;
        assert(source, source);
    }

    #[test]
    fn leaves_a_closure_that_is_no_config() {
        let source = r#"<?php
return static function ($containerConfigurator): void {
    $containerConfigurator->services()->set('some_unique_name');
};"#;
        assert(source, source);
    }

    #[test]
    fn changes_nothing_without_a_container() {
        let source = r#"<?php
use Symfony\Component\DependencyInjection\Loader\Configurator\ContainerConfigurator;

return static function (ContainerConfigurator $containerConfigurator): void {
    $containerConfigurator->services()->set('some_unique_name', App\UniqueType::class);
};"#;
        assert_rule_as(
            &ServiceSetStringNameToClassName::new(None),
            Version::new(8, 4),
            source,
            source,
        );
    }
}
