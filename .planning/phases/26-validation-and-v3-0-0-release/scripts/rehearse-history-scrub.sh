#!/usr/bin/env bash
# Plan 26-13: rehearse history-leak.py and scrub-history.sh before either
# touches this repository.
#
# Every synthetic section builds its own repository under a scratch root in
# ${TMPDIR:-/tmp}, uses made-up tokens only and passes --rehearsal. Each
# command's output is echoed indented and kept in one log; at the end the log
# is scanned and no line may carry a planted token. A line starting
# `REHEARSAL FAIL` is an expectation that did not hold; the last line is
# `rehearsal: PASS` or `rehearsal: FAIL`.
set -u

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
leak="$here/history-leak.py"
scrub="$here/scrub-history.sh"

# The owner's private directory, read before any section points
# BAUDE_LIVE_PRIVATE at a scratch one.
real_private="${BAUDE_LIVE_PRIVATE:-$HOME/.local/state/baude-v3-live}"
clone=""

root="$(mktemp -d "${TMPDIR:-/tmp}/rehearse-history-scrub.XXXXXX")"
trap 'rm -rf "$root"; [ -n "$clone" ] && rm -rf "$clone"' EXIT
mkdir -p "$root/out"
log="$root/all.log"
: > "$log"
fails=0
n=0
OUT=""
RC=0

# Synthetic repositories ignore the owner's git configuration: no hooks, no
# signing, a fixed identity and fixed dates.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Rehearsal GIT_AUTHOR_EMAIL=rehearsal@example.invalid
export GIT_COMMITTER_NAME=Rehearsal GIT_COMMITTER_EMAIL=rehearsal@example.invalid
export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'

# Made-up tokens. The output scan below requires that none of them appears.
MARK='zz-rehearsal-secret'
TOK_REPO="$MARK-repo"
TOK_MW="/nonexistent/$MARK-mw"
TOK_PATH="$MARK-path"
TOK_ALIAS="$MARK-alias"
TOK_TWIN="$MARK-twin"

say() { echo "$*" | tee -a "$log"; }
rfail() { say "REHEARSAL FAIL $*"; fails=$((fails + 1)); }
section() { say ""; say "== $1"; }

# run LABEL WANT CMD...: run CMD, keep its output in $OUT and its exit in $RC,
# echo it indented, and fail the rehearsal when WANT is a code it did not exit.
run() {
  local label="$1" want="$2"
  shift 2
  n=$((n + 1))
  OUT="$root/out/$n"
  "$@" > "$OUT" 2>&1
  RC=$?
  {
    echo "  \$ $label -> exit $RC"
    sed 's/^/    /' "$OUT"
  } | tee -a "$log"
  if [ "$want" != any ] && [ "$RC" != "$want" ]; then
    rfail "$label: exit $RC, want $want"
  fi
}

expect() { # expect LABEL FIXED-STRING: the last output holds the line
  if grep -qF -- "$2" "$OUT"; then say "  ok $1"; else rfail "$1: no line with '$2'"; fi
}
expect_not() {
  if grep -qF -- "$2" "$OUT"; then rfail "$1: unexpected '$2'"; else say "  ok $1"; fi
}
check_eq() { # check_eq LABEL A B
  if [ "$2" = "$3" ]; then say "  ok $1"; else rfail "$1"; fi
}

pid() { python3 -I -c 'import hashlib,sys; print("p:" + hashlib.sha256(sys.argv[1].encode()).hexdigest()[:12])' "$1"; }

new_repo() { # new_repo DIR: a repository on branch work with one base commit
  rm -rf "$1"
  git init -q -b work "$1"
  printf 'base\n' > "$1/README"
  printf 'shared bytes\n' > "$1/shared.txt"
  git -C "$1" add README shared.txt
  git -C "$1" commit -q -m 'base'
}
commit_all() { git -C "$1" add -A && git -C "$1" commit -q -m "$2"; }

baseline() { # baseline FILE ID:REPOSITORY...: one candidate per pair
  python3 -I - "$@" <<'PY'
import json, sys
out, pairs = sys.argv[1], sys.argv[2:]
cands = []
for pair in pairs:
    cid, repo = pair.split("=", 1)
    cands.append({
        "id": cid,
        "repository_name": repo,
        "main_worktree": "",
        "path": "",
        "recorded_branch": "refs/heads/main",
        "live_head": "refs/heads/main",
    })
json.dump({"candidates": cands}, open(out, "w"))
PY
}

# ------------------------------------------------------------------ synthetic
section synthetic
export BAUDE_LIVE_PRIVATE="$root/private-synthetic"
mkdir -m 700 "$BAUDE_LIVE_PRIVATE"
r="$root/synthetic"
new_repo "$r"
B="$(git -C "$r" rev-parse HEAD)"
printf 'the work repository is %s\n' "$TOK_REPO" > "$r/notes.md"
commit_all "$r" 'add notes'
C2="$(git -C "$r" rev-parse HEAD)"
BLOB2="$(git -C "$r" rev-parse HEAD:notes.md)"
git -C "$r" rm -q notes.md
git -C "$r" commit -q -m 'remove notes'
git -C "$r" update-ref refs/remotes/origin/main "$B"
python3 -I - "$root/synthetic-baseline.json" "$TOK_REPO" "$TOK_MW" <<'PY'
import json, sys
json.dump({"candidates": [{
    "id": "synthetic.json:1",
    "repository_name": sys.argv[2],
    "main_worktree": sys.argv[3],
    "path": sys.argv[3],
    "recorded_branch": "refs/heads/main",
    "live_head": "refs/heads/main",
}]}, open(sys.argv[1], "w"))
PY
tok="$root/synthetic-tokens.json"
run "freeze" 0 python3 -I "$leak" freeze --baseline "$root/synthetic-baseline.json" --repo "$r" --out "$tok" --rehearsal
expect "freeze passes" "freeze: PASS tokens=2"
check_eq "frozen inventory is mode 600" "$(stat -f '%Lp' "$tok" 2>/dev/null || stat -c '%a' "$tok")" 600
run "tip-only git grep finds nothing" 1 git -C "$r" grep -q -F -e "$TOK_REPO" HEAD
run "check over the range" 1 python3 -I "$leak" check --tokens "$tok" --repo "$r" --base "$B" --candidate HEAD --rehearsal
expect "ancestor-only blob found" "FAIL leak synthetic.json:1 repository blob ${BLOB2:0:12} -"
map="$root/synthetic-map.tsv"
run "blob-map" 0 python3 -I "$leak" blob-map --tokens "$tok" --repo "$r" --base "$B" --candidate HEAD --out "$map" --rehearsal
expect "one blob mapped" "blob-map: PASS blobs=1"
tree_before="$(git -C "$r" rev-parse 'HEAD^{tree}')"
run "scrub" 0 bash -c 'cd "$1" && shift && bash "$@"' _ "$r" "$scrub" --base "$B" --blob-map "$map" --tokens "$tok" --published-ns refs/26-published --rehearsal
for inv in tip-tree-unchanged count-unchanged metadata-unchanged only-mapped-blobs history-check; do
  expect "invariant $inv" "PASS $inv"
done
expect "scrub passes" "scrub: PASS backup=refs/backup/26-pre-scrub-"
backup="$(sed -n 's/^backup: //p' "$OUT")"
run "check after the scrub" 0 python3 -I "$leak" check --tokens "$tok" --repo "$r" --base "$B" --candidate HEAD --rehearsal
expect "history check passes" "history-leak: PASS commits=2"
check_eq "tip tree unchanged" "$(git -C "$r" rev-parse 'HEAD^{tree}')" "$tree_before"
run "backup's second commit still holds the token" 0 git -C "$r" grep -q -F -e "$TOK_REPO" "$backup~1"
check_eq "backup ref is the old tip" "$(git -C "$r" rev-parse "$backup~1")" "$C2"
check_eq "refs/original is empty" "$(git -C "$r" for-each-ref refs/original)" ""
check_eq "backup ref kept" "$(git -C "$r" for-each-ref --format='%(refname)' "$backup")" "$backup"

# ---------------------------------------------------------------------- paths
section paths
export BAUDE_LIVE_PRIVATE="$root/private-paths"
mkdir -m 700 "$BAUDE_LIVE_PRIVATE"
r="$root/paths"
new_repo "$r"
B="$(git -C "$r" rev-parse HEAD)"
git -C "$r" update-ref refs/remotes/origin/main "$B"
mkdir -p "$r/docs" "$r/a" "$r/b"
printf 'plain\n' > "$r/docs/$TOK_PATH.md"
commit_all "$r" 'add a page'
CA="$(git -C "$r" rev-parse HEAD)"
cp "$r/shared.txt" "$r/docs/$TOK_ALIAS.txt"
commit_all "$r" 'add an alias of a base blob'
CB="$(git -C "$r" rev-parse HEAD)"
printf 'twin bytes\n' > "$r/a/clean.txt"
printf 'twin bytes\n' > "$r/b/$TOK_TWIN.txt"
commit_all "$r" 'add one blob under two names'
CC="$(git -C "$r" rev-parse HEAD)"
check_eq "alias points at a blob the base holds" "$(git -C "$r" rev-parse "$CB:docs/$TOK_ALIAS.txt")" "$(git -C "$r" rev-parse "$B:shared.txt")"
check_eq "one blob under two names" "$(git -C "$r" rev-parse "$CC:a/clean.txt")" "$(git -C "$r" rev-parse "$CC:b/$TOK_TWIN.txt")"
baseline "$root/paths-baseline.json" "paths.json:1=$TOK_PATH" "paths.json:2=$TOK_ALIAS" "paths.json:3=$TOK_TWIN"
tok="$root/paths-tokens.json"
run "freeze" 0 python3 -I "$leak" freeze --baseline "$root/paths-baseline.json" --repo "$r" --out "$tok" --rehearsal
run "check over the range" 1 python3 -I "$leak" check --tokens "$tok" --repo "$r" --base "$B" --candidate HEAD --rehearsal
expect "name in a path" "FAIL leak paths.json:1 repository path ${CA:0:12} $(pid "docs/$TOK_PATH.md")"
expect "new path to a base blob" "FAIL leak paths.json:2 repository path ${CB:0:12} $(pid "docs/$TOK_ALIAS.txt")"
expect "second name of one blob" "FAIL leak paths.json:3 repository path ${CC:0:12} $(pid "b/$TOK_TWIN.txt")"
expect_not "no blob hit for clean bytes" " blob "
rec="$(ls "$BAUDE_LIVE_PRIVATE/history-leak/"*.tsv 2>/dev/null | head -n 1)"
if [ -n "$rec" ] && [ "$(stat -f '%Lp' "$rec" 2>/dev/null || stat -c '%a' "$rec")" = 600 ] \
  && [ "$(grep -cF "$TOK_TWIN" "$rec")" -ge 1 ]; then
  say "  ok the paths went to a 0600 private record only"
else
  rfail "private path record missing, not 0600 or without the path"
fi

# ------------------------------------------------------------------ refusals
# Each case: a fresh leaking repository, its blob map made first, then the one
# condition the scrub must refuse. The scrub exits 1 with the named line and
# `git for-each-ref`, HEAD and the status are byte-identical before and after.
section refusals
export BAUDE_LIVE_PRIVATE="$root/private-refusals"
mkdir -m 700 "$BAUDE_LIVE_PRIVATE"
stok="$root/synthetic-tokens.json"

leak_repo() { # leak_repo DIR: base, a commit adding the token, a commit removing it, a blob map
  new_repo "$1"
  LB="$(git -C "$1" rev-parse HEAD)"
  printf 'the work repository is %s\n' "$TOK_REPO" > "$1/notes.md"
  commit_all "$1" 'add notes'
  LC="$(git -C "$1" rev-parse HEAD)"
  LBLOB="$(git -C "$1" rev-parse HEAD:notes.md)"
  git -C "$1" rm -q notes.md
  git -C "$1" commit -q -m 'remove notes'
  git -C "$1" update-ref refs/remotes/origin/main "$LB"
  LMAP="$1.map.tsv"
  python3 -I "$leak" blob-map --tokens "$stok" --repo "$1" --base "$LB" --candidate HEAD --out "$LMAP" --rehearsal > /dev/null 2>&1 \
    || rfail "blob-map setup in $(basename "$1")"
}
snapshot() { # snapshot DIR FILE: every ref, HEAD and the status
  {
    git -C "$1" for-each-ref
    git -C "$1" symbolic-ref -q HEAD || echo detached
    git -C "$1" rev-parse HEAD
    git -C "$1" status --porcelain
  } > "$2" 2>&1
}
refusal() { # refusal CASE REASON DIR [SCRUB-ARGS...]
  local name="$1" reason="$2" dir="$3"
  shift 3
  snapshot "$dir" "$root/refs-before-$name"
  run "refusal $name" 1 bash -c 'cd "$1" && shift && bash "$@"' _ "$dir" "$scrub" "$@"
  if grep -qx -- "REFUSE $reason" "$OUT"; then say "  ok refusal $name: REFUSE $reason"; else rfail "refusal $name: no line 'REFUSE $reason'"; fi
  expect_not "refusal $name writes no backup" "backup: "
  snapshot "$dir" "$root/refs-after-$name"
  if cmp -s "$root/refs-before-$name" "$root/refs-after-$name"; then say "  ok refusal $name leaves every ref unchanged"; else rfail "refusal $name changed a ref, HEAD or the status"; fi
}
scrub_args() { echo --base "$LB" --blob-map "$LMAP" --tokens "$stok" --published-ns refs/26-published; }

r="$root/ref-dirty"; leak_repo "$r"
printf 'stray\n' > "$r/stray.txt"
refusal dirty dirty "$r" $(scrub_args) --rehearsal

r="$root/ref-detached"; leak_repo "$r"
git -C "$r" checkout -q --detach
refusal detached not-a-branch "$r" $(scrub_args) --rehearsal

r="$root/ref-elsewhere"; leak_repo "$r"
git -C "$r" worktree add -q -f "$root/ref-elsewhere-wt" work > /dev/null 2>&1
refusal elsewhere checked-out-elsewhere "$r" $(scrub_args) --rehearsal

r="$root/ref-unrelated-base"; leak_repo "$r"
git -C "$r" checkout -q --orphan other
git -C "$r" commit -q -m 'unrelated root'
git -C "$r" checkout -q work
UNREL="$(git -C "$r" rev-parse other)"
refusal unrelated-base base-not-ancestor "$r" --base "$UNREL" --blob-map "$LMAP" --tokens "$stok" --published-ns refs/26-published --rehearsal

r="$root/ref-remote"; leak_repo "$r"
git -C "$r" update-ref refs/remotes/origin/feature "$LC"
refusal remote-feature published "$r" $(scrub_args) --rehearsal

r="$root/ref-pull"; leak_repo "$r"
git -C "$r" update-ref refs/26-published/pull/7 "$LC"
refusal published-pull published "$r" $(scrub_args) --rehearsal

r="$root/ref-pull-blob"; leak_repo "$r"
other_tree="$(printf '100644 blob %s\tother.md\n' "$LBLOB" | git -C "$r" mktree)"
other="$(git -C "$r" commit-tree "$other_tree" -p "$LB" -m 'another commit holding the blob')"
git -C "$r" update-ref refs/26-published/pull/8 "$other"
refusal published-blob published-blob "$r" $(scrub_args) --rehearsal

r="$root/ref-merge"; leak_repo "$r"
git -C "$r" checkout -q -b side "$LB"
printf 'side\n' > "$r/side.txt"
commit_all "$r" 'side work'
git -C "$r" checkout -q work
git -C "$r" merge -q --no-ff -m 'merge side' side > /dev/null 2>&1
refusal merge merge "$r" $(scrub_args) --rehearsal

r="$root/ref-original"; leak_repo "$r"
git -C "$r" update-ref refs/original/refs/heads/keep "$LB"
refusal original original-not-empty "$r" $(scrub_args) --rehearsal
check_eq "refs/original/refs/heads/keep still holds its commit" "$(git -C "$r" rev-parse refs/original/refs/heads/keep)" "$LB"

r="$root/ref-no-evidence"; leak_repo "$r"
refusal no-evidence no-published-evidence "$r" $(scrub_args)

r="$root/ref-message"; new_repo "$r"
LB="$(git -C "$r" rev-parse HEAD)"
printf 'x\n' > "$r/x.txt"
git -C "$r" add x.txt
git -C "$r" commit -q -m "mention $TOK_REPO"
CM="$(git -C "$r" rev-parse HEAD)"
run "blob-map with a token in a commit message" 1 python3 -I "$leak" blob-map --tokens "$stok" --repo "$r" --base "$LB" --candidate HEAD --out "$root/ref-message.map" --rehearsal
expect "commit message refused" "FAIL commit-message ${CM:0:12}"

r="$root/ref-path"; new_repo "$r"
LB="$(git -C "$r" rev-parse HEAD)"
printf 'x\n' > "$r/$TOK_REPO.txt"
commit_all "$r" 'add a named file'
CP="$(git -C "$r" rev-parse HEAD)"
run "blob-map with a token in a tree path" 1 python3 -I "$leak" blob-map --tokens "$stok" --repo "$r" --base "$LB" --candidate HEAD --out "$root/ref-path.map" --rehearsal
expect "tree path refused" "FAIL path ${CP:0:12} $(pid "$TOK_REPO.txt")"

# -------------------------------------------------------------------- frozen
# The inventory is frozen once: a changed baseline cannot replace it, and
# check keeps reading the frozen file.
section frozen
r="$root/frozen"; leak_repo "$r"
run "check before" 1 python3 -I "$leak" check --tokens "$stok" --repo "$r" --base "$LB" --candidate HEAD --rehearsal
frozen_before="$(sed -n 's/^frozen: //p' "$OUT")"
cp "$stok" "$root/frozen-copy.json"
python3 -I - "$root/synthetic-baseline.json" "$root/frozen-baseline.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["candidates"][0]["repository_name"] = "zz-edited-repository"
json.dump(d, open(sys.argv[2], "w"))
PY
run "freeze against an edited baseline" 1 python3 -I "$leak" freeze --baseline "$root/frozen-baseline.json" --repo "$r" --out "$stok" --rehearsal
expect "frozen inventory refuses replacement" "FAIL frozen-differs"
if cmp -s "$stok" "$root/frozen-copy.json"; then say "  ok frozen inventory unchanged"; else rfail "frozen inventory changed"; fi
run "check after" 1 python3 -I "$leak" check --tokens "$stok" --repo "$r" --base "$LB" --candidate HEAD --rehearsal
check_eq "check reads the same frozen inventory $frozen_before" "$(sed -n 's/^frozen: //p' "$OUT")" "$frozen_before"
run "check without --tokens" 2 python3 -I "$leak" check --repo "$r" --base "$LB" --candidate HEAD --rehearsal
expect "tokens are required" "FAIL tokens-required"

# --------------------------------------------------------------- real-history
# A clone of this branch's real history, kept inside the private directory
# because it carries the private names, scrubbed without --rehearsal against
# the frozen inventory. The clone has no remote; origin/main and one
# published head are pinned to this repository's origin/main.
section real-history
real_tokens="$real_private/tokens-frozen.json"
repo="$(git -C "$here" rev-parse --show-toplevel)"
branch="$(git -C "$repo" symbolic-ref -q --short HEAD)"
main_id="$(git -C "$repo" rev-parse --verify -q origin/main)"
if [ ! -f "$real_tokens" ] || [ -z "$branch" ] || [ -z "$main_id" ]; then
  rfail "real-history needs the frozen inventory, a branch and origin/main"
else
  work_private="$real_private/scrub-rehearsal"
  mkdir -p "$work_private"
  chmod 700 "$real_private" "$work_private"
  clone="$real_private/scrub-rehearsal/clone"
  rm -rf "$clone"
  t0=$SECONDS
  run "clone the branch into the private directory" 0 git clone -q --no-local --branch "$branch" "$repo" "$clone"
  git -C "$clone" remote remove origin
  git -C "$clone" update-ref refs/remotes/origin/main "$main_id"
  git -C "$clone" update-ref refs/26-published/pull/1 "$main_id"
  export BAUDE_LIVE_PRIVATE="$work_private/private"
  mkdir -p "$BAUDE_LIVE_PRIVATE"
  chmod 700 "$BAUDE_LIVE_PRIVATE"
  say "  range: $(git -C "$clone" rev-list --count "$main_id..HEAD") commits over origin/main ${main_id:0:7}"
  # Before plan 26-13's scrub the branch leaked and the scrub had blobs to
  # swap; after it, every later candidate is already clean and the same run
  # must be a no-op. The check's own exit decides which is expected, so the
  # rehearsal stays true on every candidate plan 26-08 gates.
  run "real check before" any python3 -I "$leak" check --tokens "$real_tokens" --repo "$clone" --base "$main_id" --candidate HEAD --published-ns refs/26-published
  real_before=$RC
  case "$real_before" in
    1) say "  real history leaks before the scrub" ;;
    0) expect "real history already clean" "history-leak: PASS" ;;
    *) rfail "real check before: exit $real_before, want 0 or 1" ;;
  esac
  real_map="$BAUDE_LIVE_PRIVATE/blob-map.tsv"
  run "real blob-map" 0 python3 -I "$leak" blob-map --tokens "$real_tokens" --repo "$clone" --base "$main_id" --candidate HEAD --out "$real_map" --published-ns refs/26-published
  if [ "$real_before" = 0 ]; then expect "real blob-map is empty on a clean history" "blob-map: PASS blobs=0 "; fi
  real_tree="$(git -C "$clone" rev-parse 'HEAD^{tree}')"
  run "real scrub" 0 bash -c 'cd "$1" && shift && bash "$@"' _ "$clone" "$scrub" --base "$main_id" --blob-map "$real_map" --tokens "$real_tokens" --published-ns refs/26-published
  for inv in tip-tree-unchanged count-unchanged metadata-unchanged only-mapped-blobs history-check; do
    expect "real invariant $inv" "PASS $inv"
  done
  expect "real scrub passes" "scrub: PASS backup=refs/backup/26-pre-scrub-"
  if [ "$real_before" = 0 ]; then
    expect "real scrub rewrites nothing on a clean history" "rewritten: 0 of "
  else
    expect_not "real scrub rewrites the leaking commits" "rewritten: 0 of "
  fi
  check_eq "real refs/original is empty" "$(git -C "$clone" for-each-ref refs/original)" ""
  check_eq "real tip tree unchanged" "$(git -C "$clone" rev-parse 'HEAD^{tree}')" "$real_tree"
  run "real check after" 0 python3 -I "$leak" check --tokens "$real_tokens" --repo "$clone" --base "$main_id" --candidate HEAD --published-ns refs/26-published
  expect "real history check passes" "history-leak: PASS"
  say "  real-history duration: $((SECONDS - t0))s"
  rm -rf "$clone"
  clone=""
  if [ -e "$work_private/clone" ]; then rfail "clone left behind"; else say "  ok clone removed"; fi
fi

# ------------------------------------------------------------ output scan
section output-scan
hits="$(grep -cF "$MARK" "$log")"
if [ "$hits" = 0 ]; then say "  ok no output line carries a planted token"; else rfail "$hits output lines carry a planted token"; fi
if [ -f "$real_private/tokens-frozen.json" ]; then
  real_hits="$(python3 -I - "$real_private/tokens-frozen.json" "$log" <<'PY'
import json, sys
toks = [e["token"].encode("utf-8") for e in json.load(open(sys.argv[1]))["tokens"]]
lines = open(sys.argv[2], "rb").read().splitlines()
print(sum(1 for line in lines if any(t in line for t in toks)))
PY
)"
  if [ "$real_hits" = 0 ]; then say "  ok no output line carries a frozen private token"; else rfail "$real_hits output lines carry a frozen private token"; fi
fi

if [ "$fails" -eq 0 ]; then
  echo "rehearsal: PASS"
  exit 0
fi
echo "rehearsal: FAIL count=$fails"
exit 1
