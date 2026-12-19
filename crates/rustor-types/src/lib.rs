//! The type system the rules share: the flow pass typing every expression of a file, the signatures of the project
//! and of PHP itself, and the node helpers they read the tree with.

pub mod boolexpr;
pub mod callarg;
pub mod classsignature;
pub mod docblock;
pub mod docclass;
pub mod flow;
pub mod funccall;
pub mod nativeclass;
pub mod nativefunction;
pub mod nodeutil;
pub mod nodewalk;
pub mod phpstring;
#[cfg(any(test, feature = "testing"))]
#[allow(clippy::expect_used, clippy::panic)]
pub mod testing;
pub mod tokens;
pub mod variablescope;
