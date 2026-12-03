//! Toil tracking (ST-237): routine work done by hand is a defect in the system. Each time a
//! routine task is done by hand it is recorded in a ledger; at the threshold (default 3) the
//! task is a habit and `story lint` requires a time-boxed spike that answers whether the task
//! can be removed or made a reusable utility, and whether it should be.
//!
//! The domain (`ledger`, `rules`, `render`, `spike`) is pure. Files and stories are reached
//! through the ports in `repository` and `spike`, with in-memory fakes for tests; `project`
//! holds the file-system adapters and `cli` the `story toil` command.

pub(crate) mod cli;
pub(crate) mod codec;
pub(crate) mod ledger;
pub(crate) mod project;
pub(crate) mod render;
pub(crate) mod repository;
pub(crate) mod rules;
pub(crate) mod service;
pub(crate) mod settings;
pub(crate) mod spike;
pub(crate) mod view;

pub use cli::run;
