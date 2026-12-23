//! Rustor fixes PHP code: a Rust port of reco on php-parser-in-rust.

pub mod cli;
pub mod composer;
pub mod coverage;
pub mod importnames;
pub mod rectorconfig;
pub mod rectorconfigured;
pub(crate) mod rectorphp;
pub mod rectorskip;
pub mod registry;
pub mod rule;

pub use rustor_base::{classresolver, classsignature, methodusage, rector, servicemap};
pub mod set;
pub mod typeguard;

#[cfg(test)]
pub(crate) use rustor_base::testing;
