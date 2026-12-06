# Phase 25 deferred items

- 2026-12-06, plan 25-01 Task 1: `git::tests::remote_query::remote_query_uses_one_deadline_across_remotes` missed its 2600 ms wall-clock bound, at 4.07 s in the full baude-core run and 3.21 s run alone, at load averages of 22 to 63. `remote_query_does_not_wait_for_an_escaped_stderr_holder` also missed its bound in the full run and passed alone. baude-core/src/git.rs is unchanged by this plan. Out of scope here; plan 25-07 full gates on a quiet host decide whether it is flaky.
  Update, same day: both tests passed in the final full baude-core run at 6eed333, 756 of 756, at load average 27, so they read as load-sensitive, not broken.
