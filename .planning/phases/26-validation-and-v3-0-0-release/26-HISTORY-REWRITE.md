# Phase 26: history rewrite map

Plan 26-13 scrubbed the private audit names out of this branch's unpublished history with `git filter-branch --index-filter`, over `f64393f..gsd/v3.0-pinned-default-rows`. The rewrite swapped only the three mapped blobs. Paths, modes, messages, authors and dates are unchanged, and so is the tip tree.

| Field | Value |
|---|---|
| Base | `f64393fd3537e587fbccf7506ec1bdacdd3a397f`, origin/main. No round has recorded a `pushed_sha`, so nothing on the branch is published |
| Backup ref | `refs/backup/26-pre-scrub-20261208T174623Z`, at the old tip `449696c`. It is local only and never pushed |
| Time | 2026-12-08T17:46:23Z |
| Commits in range | 217: 57 rewritten, 160 unchanged and left out of the table below |

Planning files written before the rewrite cite the old ids, including the review ledger rounds. Each old id below stays resolvable through the backup ref, `git show refs/backup/26-pre-scrub-20261208T174623Z`, for as long as the owner keeps it. The table maps each old id to its rewritten commit. To restore the old history exactly, run `git reset --keep refs/backup/26-pre-scrub-20261208T174623Z`.

| Old | New | Subject |
|---|---|---|
| `f6fc74b` | `8cc1f80` | docs(25): record UAT and accept the held-default override |
| `f7a57a6` | `6426731` | docs(25): mark phase 25 complete |
| `06cf296` | `fa69e9f` | docs(phase-25): add security threat verification |
| `7ae3d1f` | `81172e0` | docs(phase-25): add validation strategy audit |
| `4618b85` | `b6f9663` | docs(26): smart discuss context |
| `a698145` | `0e5b20c` | docs(26): correct the audited row example in context |
| `baa10ce` | `6f991cc` | docs(26): research |
| `1287ac1` | `712bb3f` | docs(phase-26): add validation strategy |
| `8f0ffb1` | `d4449e7` | docs(26): pattern map |
| `8bb4cbb` | `ebc0b32` | docs(26): plans |
| `19644d8` | `fb71d39` | docs: cross-AI review for phase 26 |
| `3c48bc7` | `a95a368` | docs(26): revise plans from cycle 1 review |
| `16a7d47` | `0f53478` | docs: cross-AI review for phase 26 |
| `6a61276` | `889ba4f` | docs(26): revise plans from cycle 2 review |
| `5a39826` | `cfcfa8f` | docs: cross-AI review for phase 26, cycle 3 |
| `547d996` | `596f768` | docs(26): final revision from cycle 3 review |
| `4f6664b` | `d115ca8` | docs(26): mark research open questions resolved |
| `0ca0720` | `9a75cc9` | docs(26): record phase 26 as planned |
| `107091e` | `024c008` | test(26-01): pin the demoted wording of the migration notice |
| `40362aa` | `9c8de1c` | fix(26-01): name demoted repositories in the migration notice |
| `d9b961c` | `6e91af0` | test(26-01): the i modal names a demoted repository and keeps it across a recheck |
| `8152a83` | `4a7f11b` | fix(26-01): label demoted repositories in the i modal and keep the label across rechecks |
| `1b0029c` | `e50d50c` | docs(26-01): complete the demoted migration notice plan |
| `7537692` | `a1de7fa` | test(26-02): GET /rows names a demoted repository until its default changes |
| `c823196` | `ef37313` | fix(26-02): serve a demoted migration note on GET /rows and keep it until the default changes |
| `94cbeff` | `2ede717` | test(26-02): the PWA names a demoted repository |
| `545cbf6` | `4c111e1` | fix(26-02): label demoted repositories in the PWA |
| `6569ab1` | `b94578e` | docs(26-02): complete the demoted migration note on GET /rows and the PWA plan |
| `c1156e4` | `1a20067` | test(26-03): walk every pinning transition on a clone and on a git init repository |
| `f0b201d` | `cba71fb` | test(26-03): assert every resolution step on the saved state file |
| `3e3cf90` | `fe1e25c` | test(26-03): migrate and reuse a default on a git init repository |
| `eb66bf1` | `c680b8c` | docs(26-03): complete the criterion 1 end-to-end tests plan |
| `952442a` | `d539837` | docs(26-05): add the upgrading to 3.0 section |
| `cdb1481` | `f6cca29` | docs(26-05): add the checked v3.0.0 release text |
| `7c74df1` | `af02817` | test(26-05): check generated release notes, the merged message, the release tree and the body |
| `29c30a3` | `f6d5d06` | docs(26-05): complete the upgrading section and release text plan |
| `c46acd1` | `3adabb8` | test(26-04): migrate a git init repository in the core and the daemon |
| `6c9b295` | `801bd1a` | test(26-04): walk every pinning transition through the daemon on a git init repository |
| `b25c1ff` | `ef1a328` | docs(26-04): complete the criterion 1 core and daemon init-shape tests plan |
| `988c26c` | `b623dff` | test(26-06): reproduce criterion 5 against released v2.8.1 |
| `d941cae` | `26b6a26` | fix(26-06): keep the drill from writing bytecode beside the scripts |
| `8a9ec09` | `e1e08db` | test(26-06): reproduce criterion 5 against v2.9.0 and drill the downgrade |
| `6ca71d3` | `83926ac` | docs(26-06): complete the criterion 5 and downgrade drill plan |
| `dbf03ff` | `06dc8b8` | test(26-14): map criterion 1 routes by shape and test a held default on an init repository |
| `ffa97a9` | `c665eef` | test(26-14): prove the removed, detached and recorded-head routes on an init repository |
| `44fc1a3` | `11b90d9` | test(26-14): prove the fallbacks and refusals on a clone without a recorded head |
| `4712acd` | `c438f9b` | docs(26-14): complete the criterion 1 route-by-shape matrix plan |
| `b921c47` | `75eb7fe` | test(26-07): judge the live migration from what the run showed, rehearsed end to end |
| `0678c39` | `04669c9` | test(26-07): rehearse every outcome kind, a rejudge, and refusals of damage, stale input and bad records |
| `f566587` | `17c087a` | test(26-07): rehearse preflight, the destination rule and the exclusive archive |
| `f655396` | `c5d738b` | test(26-07): stamp UTC times without the deprecated utcnow |
| `d8bf342` | `28e6de3` | docs(26-07): record the audit candidates by stable id |
| `431b6d6` | `a138f4d` | test(26-07): name the archive mode function archive_mode |
| `05f5bfb` | `5899466` | docs(26-07): complete the live migration check plan |
| `5232865` | `e1de2d7` | test(26-13): scan and scrub unpublished history by tree entry with a frozen inventory |
| `d446e7d` | `364835a` | docs(26-13): redact private audit names from the planning records |
| `449696c` | `e1ad878` | test(26-13): rehearse the scrub refusals and the real history |
