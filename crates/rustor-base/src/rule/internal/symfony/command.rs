//! Tells console commands.

use php_parser::ast::StmtClass;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::rule::internal::objecttype::Resolver;

/// The console command base class.
pub const COMMAND_CLASS: &str = "Symfony\\Component\\Console\\Command\\Command";
/// Registers a console command.
pub const AS_COMMAND_ATTRIBUTE: &str = "Symfony\\Component\\Console\\Attribute\\AsCommand";

/// Whether a named class is proven to extend the console Command.
pub fn is_command(class: &StmtClass<'_>, resolver: &Resolver<'_, '_, '_>) -> bool {
    class.name.is_some()
        && attributes_resolved_name(&class.attributes)
            .is_some_and(|name| resolver.is_subtype(name.strip_prefix('\\').unwrap_or(name), COMMAND_CLASS))
}
