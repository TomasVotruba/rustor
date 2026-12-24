//! The refactoring rules, grouped like Rector's packages, each set in its own crate, and the analysis they share.

pub use rustor_base::rule::internal;
/// The rules of Rector itself, one crate per package.
pub mod core {
    pub use rustor_carbon::*;
    pub use rustor_code_quality::*;
    pub use rustor_coding_style::*;
    pub use rustor_dead_code::*;
    pub use rustor_php::*;
    pub use rustor_type_declaration::*;
}
pub use rustor_doctrine as doctrine;
pub use rustor_downgrade as downgrade;
/// The rules of Rector's own tests, run only by a rector.php naming their test class.
pub use rustor_fixture_rules as fixture;
pub use rustor_pest as pest;
pub use rustor_phpunit as phpunit;
pub use rustor_symfony as symfony;
