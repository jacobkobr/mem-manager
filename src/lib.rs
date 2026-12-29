//! mem-manager: what is using RAM and GPU memory, and what can be closed.
//!
//! `sampler` makes the Windows calls. `model` holds plain data and rules and
//! never calls Windows, so all of it can be tested from recordings.

pub mod model;
pub mod sampler;
pub mod ui;
