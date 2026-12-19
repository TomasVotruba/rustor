//! What every rule builds on: the rule trait, the class and signature analysis and the shared helpers.

pub mod classresolver;
pub mod methodusage;
pub mod rector;
pub mod servicemap;

pub use rustor_types::classsignature;

pub mod rule {
    //! The analysis the rules share.
    pub mod internal;
}

#[cfg(any(test, feature = "testing"))]
#[allow(clippy::expect_used, clippy::panic)]
pub mod testing;
