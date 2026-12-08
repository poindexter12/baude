# Phase 26: audit candidates by stable id

Status: pending owner disposition at plan 26-10 Task 2

Written read-only by `scripts/check-live-migration.py baseline`. A candidate is a
`primary_default` row in a schema 3 state file that is detached, whose repository records
no `refs/remotes/<remote>/HEAD`, or whose recorded branch is not the target of any
recorded remote HEAD. That is a display heuristic only: it predicts no outcome. The
verdict for each audited id comes from what the owner's own run shows, judged by `after`.

Ids are `<state filename>:<checkout key>`, taken from the file and the row, so a rerun
cannot reassign one. Repository names, paths and branches are in the private list,
`audit-baseline.md` in the private directory, never here. The owner gives every id one
line in the private `dispositions.txt`: `<id> audit` or `<id> exclude <reason>`.

Candidates: 9, 9 from TUI stores and 0 from daemon stores.

| id | place | baude-made | reason |
|---|---|---|---|
| `state-ado.json:1` | linked | no | off-recorded-head |
| `state-iarx-com.json:1` | linked | yes | off-recorded-head |
| `state-iarx-com.json:72` | linked | yes | off-recorded-head |
| `state-iarx-com.json:79` | main | no | off-recorded-head |
| `state-iarx-com.json:81` | main | no | off-recorded-head |
| `state-marketplaces.json:2` | main | no | off-recorded-head |
| `state-marketplaces.json:3` | main | no | off-recorded-head |
| `state-marketplaces.json:67` | main | no | off-recorded-head |
| `state-poindexter12.json:130` | main | no | off-recorded-head |

State files read: 12. Already migrated and skipped: none.
