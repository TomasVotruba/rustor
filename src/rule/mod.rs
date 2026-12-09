//! The refactoring rules, grouped like Rector's packages, each set in its own crate, and the analysis they share.

pub use rustor_base::rule::internal;
pub use rustor_core as core;
pub use rustor_doctrine as doctrine;
pub use rustor_downgrade as downgrade;
pub use rustor_pest as pest;
pub use rustor_phpunit as phpunit;
pub use rustor_symfony as symfony;
