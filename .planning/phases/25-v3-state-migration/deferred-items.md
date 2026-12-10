# Phase 25 deferred items

- 2026-12-06, plan 25-01 Task 1: `git::tests::remote_query::remote_query_uses_one_deadline_across_remotes` missed its 2600 ms wall-clock bound, at 4.07 s in the full baude-core run and 3.21 s run alone, at load averages of 22 to 63. `remote_query_does_not_wait_for_an_escaped_stderr_holder` also missed its bound in the full run and passed alone. baude-core/src/git.rs is unchanged by this plan. Out of scope here; plan 25-07 full gates on a quiet host decide whether it is flaky.
  Update, same day: both tests passed in the final full baude-core run at 6eed333, 756 of 756, at load average 27, so they read as load-sensitive, not broken.
- 2026-12-07, plan 25-04 Task 3: workspace `cargo clippy --all-targets -- -D warnings` exits 101 on `baude-core/src/persist.rs:3217`, `assert!(SCHEMA_VERSION > LAST_V2_SCHEMA_VERSION);`, clippy::assertions_on_constants, which suggests `const { assert!(..) }`. The line came from plan 25-01, commit 8235db4, in a test module outside 25-04's files; plans 25-01 and 25-02 both left the first clippy pass to 25-07. `cargo clippy -p baude --all-targets -- -D warnings` exits 0. Plan 25-07's gate must fix this one line.
  Resolved: commit e87cefc made it a compile-time `const { assert!(..) }`, and workspace clippy and fmt are clean as of 1b3e8d1. Plan 25-07's gates confirm it.
- 2026-12-07, plan 25-05 Task 3: the full `cargo nextest run -p bauded --no-fail-fast` at 11cfe14, load average 28 to 31, ran 266 tests: 263 passed and 3 failed on wall-clock or process-timing checks. None of the three runs the migration code.
  - `matrix_drift_row_set_change_is_409_then_resend_executes_then_replay_is_404`: "a 409 stopped agent". Passed when run alone.
  - `refresh_default::refresh_default_refuses_refreshes_beyond_capacity`: "the ssh double never started within 5 s". Passed when run alone.
  - `removals_admission_in_another_repository_survives_the_commit`: the 22.1-10 two-second window pin took 4.45 s in the full run, then 2.54 s alone. At the plan base e87cefc, with this plan's manager.rs and api.rs checked out, it passed once and then missed at 2.27 s. At HEAD it passed on the next run. So it is load-sensitive at the base too, not a regression from this plan. Plan 25-07's full gates on a quieter host should confirm.

## Follow-ups accepted at UAT, 2026-12-07

- IN-01: the announcement, `i` modal and PWA say "left as it was" for held and removed repositories that were demoted. Reword and split the counts before the v3.0.0 release, Phase 26.
- IN-06: no core backstop refuses a schema 4 write over a path that still needs migration; guards are three hand-placed checks. Not reachable today. Candidate for a later hardening phase.
- IN-07: the WR-01 degraded-write message shares the single restore-error slot and can be replaced by a later Phase A error.
- IN-08: several persisted variants are absent from both schema 3 goldens.
