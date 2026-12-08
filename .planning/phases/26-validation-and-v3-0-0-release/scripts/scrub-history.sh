#!/usr/bin/env bash
# Plan 26-13: rewrite only unpublished commits so no ancestor keeps a private
# audit name, behind a backup ref and five invariants.
#
#   scrub-history.sh --base REF --blob-map FILE --tokens FILE --published-ns NS [--rehearsal]
#
# Run from the repository root with the branch checked out. The blob map is
# what `history-leak.py blob-map` wrote: `<old oid> TAB <new oid>` lines. The
# rewrite is `git filter-branch --index-filter`, never forced, over
# `<base>..<branch>`; it swaps only mapped blob ids, so paths, modes, messages,
# authors and dates are kept. Nothing is pushed and nothing is deleted except
# the one `refs/original/refs/heads/<branch>` ref this run wrote.
#
# Refusals print `REFUSE <reason>` and exit 1 before any write: REFUSE dirty,
# REFUSE not-a-branch, REFUSE checked-out-elsewhere, REFUSE base-not-ancestor,
# REFUSE merge, REFUSE published (a range commit reachable from --remotes or
# the published namespace), REFUSE bad-map, REFUSE published-blob (a map key
# reachable from them), REFUSE original-not-empty and, without --rehearsal,
# REFUSE no-published-evidence. The backup ref refs/backup/26-pre-scrub-<UTC
# stamp> is written next, before the rewrite; on an invariant FAIL the script
# prints the RECOVERY command and does not run it.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
leak="$here/history-leak.py"

base="" map="" tokens="" ns="" rehearsal=0
while [ $# -gt 0 ]; do
  case "$1" in
    --base) base="$2"; shift 2 ;;
    --blob-map) map="$2"; shift 2 ;;
    --tokens) tokens="$2"; shift 2 ;;
    --published-ns) ns="${2%/}"; shift 2 ;;
    --rehearsal) rehearsal=1; shift ;;
    *) echo "REFUSE usage"; exit 1 ;;
  esac
done
if [ -z "$base" ] || [ -z "$map" ] || [ -z "$tokens" ] || [ -z "$ns" ]; then
  echo "REFUSE usage"; exit 1
fi

export GIT_OPTIONAL_LOCKS=0 LC_ALL=C
refuse() { echo "REFUSE $1"; exit 1; }

# ---- refusals, all before any write
[ -z "$(git status --porcelain)" ] || refuse dirty
ref="$(git symbolic-ref -q HEAD)" || refuse not-a-branch
case "$ref" in refs/heads/*) ;; *) refuse not-a-branch ;; esac
branch="${ref#refs/heads/}"

top="$(git rev-parse --show-toplevel)"
top_real="$(cd "$top" && pwd -P)"
wt="" elsewhere=0
while IFS= read -r line; do
  case "$line" in
    "worktree "*) wt="${line#worktree }" ;;
    "branch $ref")
      if [ "$(cd "$wt" 2>/dev/null && pwd -P || printf '%s' "$wt")" != "$top_real" ]; then elsewhere=1; fi ;;
  esac
done < <(git worktree list --porcelain)
[ "$elsewhere" -eq 0 ] || refuse checked-out-elsewhere

base_id="$(git rev-parse --verify -q "$base^{commit}")" || refuse base-not-ancestor
git merge-base --is-ancestor "$base_id" HEAD || refuse base-not-ancestor
[ -z "$(git rev-list --merges "$base_id..HEAD")" ] || refuse merge

all="$(git rev-list --count "$base_id..HEAD")"
unpublished="$(git rev-list --count "$base_id..HEAD" --not --remotes "--glob=$ns/*")"
[ "$all" = "$unpublished" ] || refuse published

[ -f "$map" ] || refuse bad-map
work="$(mktemp -d "${TMPDIR:-/tmp}/scrub-history.XXXXXX")"
trap 'rm -rf "$work"' EXIT
if ! perl -ne 'exit 1 unless /\A[0-9a-f]{40}\t[0-9a-f]{40}\n\z/' "$map"; then refuse bad-map; fi
cut -f1 "$map" | sort -u > "$work/keys"
while IFS=$'\t' read -r _old new; do
  [ "$(git cat-file -t "$new" 2>/dev/null)" = blob ] || refuse bad-map
done < "$map"
if [ -s "$work/keys" ]; then
  git rev-list --objects --no-object-names --remotes "--glob=$ns/*" "$base_id" | sort -u > "$work/published-objects"
  [ -z "$(comm -12 "$work/keys" "$work/published-objects")" ] || refuse published-blob
fi

[ -z "$(git for-each-ref refs/original)" ] || refuse original-not-empty
if [ "$rehearsal" -eq 0 ] && [ -z "$(git for-each-ref "$ns")" ]; then refuse no-published-evidence; fi

# ---- backup ref first
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
backup="refs/backup/26-pre-scrub-$stamp"
git update-ref "$backup" HEAD ""
backup_id="$(git rev-parse "$backup")"
echo "backup: $backup"

recovery() { echo "RECOVERY git reset --keep $backup"; exit 1; }

old_tree="$(git rev-parse 'HEAD^{tree}')"
git rev-list --reverse "$base_id..HEAD" > "$work/old-commits"
meta() { git log --reverse --format='%s%x00%an%x00%ae%x00%ad%x00%cn%x00%ce%x00%cd' --date=raw "$base_id..HEAD"; }
meta > "$work/old-meta"

# ---- the rewrite: swap only mapped blob ids in each commit's index
cat > "$work/filter.pl" <<'PERL'
use strict;
my %m;
open(my $fh, '<', $ENV{SCRUB_BLOB_MAP}) or die "map\n";
while (my $l = <$fh>) { chomp $l; my ($o, $n) = split /\t/, $l; $m{$o} = $n; }
close $fh;
local $/ = "\0";
while (my $rec = <STDIN>) {
  chomp $rec;
  if ($rec =~ /\A(\d+) ([0-9a-f]+) (\d)\t(.*)\z/s && exists $m{$2}) {
    print "$1 $m{$2} $3\t$4\0";
  }
}
PERL
export SCRUB_BLOB_MAP="$map" SCRUB_FILTER_PL="$work/filter.pl"
filter='git ls-files -s -z | perl "$SCRUB_FILTER_PL" | git update-index -z --index-info'
if ! FILTER_BRANCH_SQUELCH_WARNING=1 git filter-branch -d "$work/rewrite" --index-filter "$filter" -- "$base_id..$branch" > "$work/filter.log" 2>&1; then
  echo "FAIL filter-branch"
  recovery
fi

# ---- five invariants
failed=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; failed=1; }

[ "$(git rev-parse 'HEAD^{tree}')" = "$old_tree" ] && pass tip-tree-unchanged || fail tip-tree-unchanged
git rev-list --reverse "$base_id..HEAD" > "$work/new-commits"
[ "$(wc -l < "$work/new-commits")" = "$(wc -l < "$work/old-commits")" ] && pass count-unchanged || fail count-unchanged
meta > "$work/new-meta"
cmp -s "$work/old-meta" "$work/new-meta" && pass metadata-unchanged || fail metadata-unchanged

cat > "$work/pairs.pl" <<'PERL'
use strict;
my %m;
open(my $fh, '<', $ENV{SCRUB_BLOB_MAP}) or die "map\n";
while (my $l = <$fh>) { chomp $l; my ($o, $n) = split /\t/, $l; $m{$o} = $n; }
close $fh;
local $/ = "\0";
my ($i, $bad) = (0, 0);
while (my $rec = <STDIN>) {
  chomp $rec;
  next if $i++ % 2;
  my ($om, $nm, $oo, $no, $st) = split / /, substr($rec, 1);
  $bad++ unless $st eq 'M' && $om eq $nm && exists $m{$oo} && $m{$oo} eq $no;
}
print "$bad\n";
PERL
bad=0
if [ "$(wc -l < "$work/new-commits")" = "$(wc -l < "$work/old-commits")" ]; then
  while IFS=$'\t' read -r o n; do
    c="$(git diff-tree -r -z --no-renames "$o" "$n" | perl "$work/pairs.pl")"
    bad=$((bad + c))
  done < <(paste "$work/old-commits" "$work/new-commits")
else
  bad=1
fi
[ "$bad" -eq 0 ] && pass only-mapped-blobs || fail only-mapped-blobs

check_args=(check --tokens "$tokens" --repo . --base "$base_id" --candidate HEAD --published-ns "$ns")
[ "$rehearsal" -eq 1 ] && check_args+=(--rehearsal)
if python3 -I "$leak" "${check_args[@]}" > "$work/check.out" 2>&1; then
  sed 's/^/  /' "$work/check.out"
  pass history-check
else
  sed 's/^/  /' "$work/check.out"
  fail history-check
fi

[ "$failed" -eq 0 ] || recovery

# ---- drop only the original ref this run wrote, guarded by its old value
if git show-ref --verify -q "refs/original/$ref"; then
  git update-ref -d "refs/original/$ref" "$backup_id"
fi
if [ -n "$(git for-each-ref refs/original)" ]; then
  echo "FAIL original-left"
  recovery
fi

private="${BAUDE_LIVE_PRIVATE:-$HOME/.local/state/baude-v3-live}"
mkdir -p "$private/scrub"
chmod 700 "$private" "$private/scrub"
rmap="$private/scrub/rewrite-map-$stamp.tsv"
(
  umask 077
  : > "$rmap"
  while IFS=$'\t' read -r o n; do
    printf '%s\t%s\t%s\n' "$o" "$n" "$(git log -1 --format=%s "$n")" >> "$rmap"
  done < <(paste "$work/old-commits" "$work/new-commits")
)
chmod 600 "$rmap"
rewritten="$(awk -F'\t' '$1 != $2' "$rmap" | wc -l | tr -d ' ')"
echo "rewritten: $rewritten of $all"
echo "scrub: PASS backup=$backup"
