//! Declarative architecture blueprints: a logical shape of slots, typed ports and flows,
//! bound to implementations, proven by witness commands, and frozen by a lock.
//!
//! The data types live in `bonsai-arch-config`; this crate holds the logic. The shape digest
//! is frozen: it must keep producing the digests already committed in lock files.

mod lock;
mod scaffold;
mod shape;
mod witness;

pub use lock::{check_lock, create_lock};
pub use scaffold::{scaffold_files, ScaffoldFile, ScaffoldLanguage};
pub use shape::{shape_digest, validate, validate_evolution, ChangeClass, ShapeDiff};
pub use witness::{run_witnesses, run_witnesses_captured};
