//! `mt-encode`: makes one output of one file. What to make is decided by `mt-task`; this does it.
//!
//! Two threads read the file, each by itself: one for the picture (copied, or decoded and encoded), one for the sound. The
//! caller's thread writes, always the packet that is due next. Frames are counted, never timed: a frame that is missing or
//! cannot be decoded ends the job, it is not papered over with its neighbour.
//!
//! The output has a working name until it is whole, has been opened again and its frames counted. Only then does it get its
//! name, and never over a file that is there.
pub mod av;
pub mod color;
pub mod command;
pub mod input;
pub mod job;
pub mod publish;
mod audio;
mod card;
mod video;

pub use input::{probe, Facts};
pub use job::{run, Done, Job};
pub use video::{faster, try_encoder};
