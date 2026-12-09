//! The refactoring rules, grouped like Rector's packages, and the analysis
//! they share.

pub mod core;
pub mod doctrine;
pub mod downgrade;
pub use rustor_base::rule::internal;
pub mod pest;
pub mod phpunit;
pub use rustor_symfony as symfony;
