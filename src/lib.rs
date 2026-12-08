//! Rustor fixes PHP code: a Rust port of reco on php-parser-in-rust.

pub mod classresolver;
pub mod classsignature;
pub mod cli;
pub mod composer;
pub mod coverage;
pub mod importnames;
pub mod methodusage;
pub mod rector;
pub mod registry;
pub mod rule;
pub mod servicemap;
pub mod set;

#[cfg(test)]
pub(crate) mod testing;
