//! `mt-task`: what the transcoder decides, apart from doing it. Every function takes facts and returns an answer, so each bad
//! case is a test. No disk, no window, no FFmpeg.
//!
//! - [`delivery`]: a delivery (what is made of a file) and its JSON: shared as files, settings it does not know are kept.
//! - [`task`]: a task, its files and outputs, trims, and what a restart makes of them.
//! - [`name`]: file names from a pattern, and `_v002` for a repeat. Nothing is overwritten.
//! - [`shape`]: where the picture sits in another shape: whole, with black bars.
//! - [`sound`]: as it is, the stereo in the file, or 5.1 mixed down.
//! - [`options`]: the encoder's options and whole commands, as people who know FFmpeg write them.
//! - [`way`]: copy, straight, or through the card.
#![forbid(unsafe_code)]

pub mod delivery;
pub mod name;
pub mod options;
pub mod shape;
pub mod sound;
pub mod task;
pub mod way;

pub use qcv_timeline::Rate;
