//! File operations: copy, move, delete, rename, with a pausable, cancellable job queue.
//! No UI dependencies. macOS only (uses clonefile(2) and copyfile(3)).
mod copy;
mod engine;

pub use copy::{hash_file, ConflictPolicy};
pub use engine::{Engine, ItemResult, JobHandle, JobKind, JobReport, JobSpec, JobState, Progress, RemoteItem, Transport, TransportRef};
mod trash;
pub use trash::{put_back, trash, Trashed};
mod undo;
pub use undo::{undo_moves, MoveUndo};
