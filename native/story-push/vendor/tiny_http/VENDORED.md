# Vendored tiny_http 0.12.0

This is `tiny_http` 0.12.0 from crates.io (the newest release), used through
`[patch.crates-io]` in `native/story-push/Cargo.toml`. It is the published
source with these changes only:

1. `src/util/task_pool.rs`, `TaskPool::spawn` (ST-144): a lost wakeup. A worker
   that `notify_one` has woken still counts in `waiting_tasks` until it takes
   the lock again, so a second connection that arrives before then is queued
   with a notification no idle worker receives. It waits until some other
   connection closes. `spawn` now queues a task only while the idle workers
   outnumber the tasks already queued, and otherwise starts a thread.
2. `src/lib.rs`: `#![allow(unused_imports, dead_code)]` for two rustc warnings
   the published source already has.

The regression test is `bursts::every_request_of_a_burst_of_new_connections_is_answered_while_others_idle`
in `native/story-push/tests/mcp_http.rs`.

Remove this directory and the patch entry when an upstream release carries
the fix. The licenses (`LICENSE-MIT`, `LICENSE-APACHE`) are upstream's.
