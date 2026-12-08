#!/usr/bin/env bash
# Phase 26 plan 26-07: rehearse check-live-migration.py end to end on scratch
# pairs before the owner's one-way live run.
#
# usage: bash rehearse-live-check.sh
#
# Every pair is built by c5.sh pair-v2, which has released v2.9.0 write the
# schema 3 files on a scratch clone, and every binary runs under `env -i` with
# HOME, XDG_CONFIG_HOME and XDG_DATA_HOME inside the pair, so nothing reads or
# writes ~/.config/baude and no live checkout is touched. The build under test
# is `c5.sh head`. Daemon files are launched through live-daemon-capture.sh,
# the same script the owner runs in plan 26-10.
#
# Every check-live-migration.py call passes --rehearsal and its own private
# directory under <c5 root>/rehearsal-private. Each call's output is written
# to <c5 root>/rehearsal-logs/<step>.log and echoed indented, so a refusal the
# rehearsal expects never starts a line with `REHEARSAL FAIL`; only an
# expectation that does not hold does, and it stops the script with exit 1.
# The last line is `rehearsal: PASS`.
set -u

die() { echo "rehearse: $*" >&2; exit 2; }

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P) || die "cannot resolve the script directory"
C5="$SCRIPT_DIR/c5.sh"
CHECK="$SCRIPT_DIR/check-live-migration.py"
CAPTURE="$SCRIPT_DIR/live-daemon-capture.sh"
DRIVE="$SCRIPT_DIR/drive_tui.py"
SCREEN="$SCRIPT_DIR/screen.py"
for f in "$C5" "$CHECK" "$CAPTURE" "$DRIVE" "$SCREEN"; do [ -f "$f" ] || die "missing $f"; done
PY=/usr/bin/python3
WS=c5

ROOT_IN=${C5_ROOT:-${TMPDIR:-/tmp}/baude-c5}
case "$ROOT_IN" in /*) ;; *) die "C5_ROOT must be an absolute path" ;; esac
mkdir -p "$ROOT_IN" || die "cannot create $ROOT_IN"
ROOT=$(cd "$ROOT_IN" && pwd -P) || die "cannot resolve $ROOT_IN"
case "$ROOT/" in "$HOME/.config"/*) die "root is under \$HOME/.config" ;; esac

LOGS="$ROOT/rehearsal-logs"
PRIVATE="$ROOT/rehearsal-private"
rm -rf "$LOGS" "$PRIVATE"
mkdir -p "$LOGS" || die "cannot create $LOGS"
mkdir -m 700 -p "$PRIVATE" || die "cannot create $PRIVATE"

# --- process hygiene ------------------------------------------------------------

cleanup() {
	local pid
	for pid in $(pgrep -f -- "$ROOT/rehearsal-" 2>/dev/null); do
		[ "$pid" = "$$" ] && continue
		kill -TERM "$pid" 2>/dev/null && echo "cleanup: stopped leftover pid $pid"
	done
}
trap cleanup EXIT

bad() {
	echo "REHEARSAL FAIL $*"
	exit 1
}

say() { echo "rehearsal: $*"; }

# --- environment and checker calls ------------------------------------------------

# The pair's environment, the shell `before` runs in.
penv() { # penv <pair> <command...>
	local P=$1
	shift
	env -i PATH=/usr/bin:/bin HOME="$P/home" XDG_CONFIG_HOME="$P/xdg" XDG_DATA_HOME="$P/data" "$@"
}

# The launch environment: the pair's plus only what a launch adds.
lenv() { # lenv <pair> <command...>
	local P=$1
	shift
	env -i PATH=/usr/bin:/bin TERM=xterm-256color HOME="$P/home" XDG_CONFIG_HOME="$P/xdg" \
		XDG_DATA_HOME="$P/data" CLAUDE_CONFIG_DIR="$P/home/.claude" BAUDE_WORKSPACE=$WS \
		BAUDE_CLAUDE_CMD=true "$@"
}

CK_RC=0
CK_ENV=()
ck() { # ck <step> <pair> <checker args...>: run the checker in the pair's environment
	# plus any NAME=VALUE in CK_ENV
	local step=$1 P=$2
	shift 2
	penv "$P" ${CK_ENV[@]+"${CK_ENV[@]}"} "$PY" -I -B "$CHECK" "$@" >"$LOGS/$step.log" 2>&1
	CK_RC=$?
	echo "--- $step: exit $CK_RC"
	sed 's/^/    /' "$LOGS/$step.log"
}

has() { grep -qxF -- "$2" "$LOGS/$1.log"; }

expect_pass() { # expect_pass <step> <final line> [<line>...]
	local step=$1 line
	shift
	[ "$CK_RC" -eq 0 ] || bad "$step exited $CK_RC, expected 0"
	for line in "$@"; do has "$step" "REHEARSAL $line" || bad "$step lacks the line: $line"; done
	say "$step passed as expected"
}

expect_fail() { # expect_fail <step> <check> [<line>...]: exit 1 and `FAIL <check>`
	local step=$1 check=$2 line
	shift 2
	[ "$CK_RC" -eq 1 ] || bad "$step exited $CK_RC, expected 1"
	has "$step" "REHEARSAL FAIL $check" || bad "$step did not fail $check"
	for line in "$@"; do has "$step" "REHEARSAL $line" || bad "$step lacks the line: $line"; done
	say "$step refused as expected: FAIL $check"
}

ids_of() { # ids_of <step>: the sorted candidate ids a baseline printed
	sed -n 's/^REHEARSAL candidate \([^ ]*\) .*/\1/p' "$LOGS/$1.log" | sort | tr '\n' ' ' | sed 's/ $//'
}

c5() { # c5 <step> <args...>: c5.sh with its output logged
	local step=$1
	shift
	bash "$C5" "$@" >"$LOGS/$step.log" 2>&1
	local rc=$?
	echo "--- c5 $step: exit $rc"
	sed 's/^/    /' "$LOGS/$step.log"
	return $rc
}

# --- pairs ------------------------------------------------------------------------

TUI_KEY=""
DAEMON_KEY=""
PAIR=""
CLONE=""
new_pair() { # new_pair <name>: a fresh schema 3 pair written by v2.9.0
	local name=$1
	case "$name" in rehearsal-?*) ;; *) die "pair names start rehearsal-" ;; esac
	PAIR="$ROOT/$name"
	rm -rf "$PAIR"
	C5_PAIR=$name c5 "pair-v2-$name" pair-v2 v2.9.0 || bad "c5.sh pair-v2 for $name failed"
	TUI_KEY=$(sed -n 's/^tui_key=\([0-9]*\) .*/\1/p' "$LOGS/pair-v2-$name.log" | head -n 1)
	DAEMON_KEY=$(sed -n 's/^daemon_key=\([0-9]*\) .*/\1/p' "$LOGS/pair-v2-$name.log" | head -n 1)
	[ -n "$TUI_KEY" ] && [ -n "$DAEMON_KEY" ] || bad "pair-v2 printed no keys for $name"
	CLONE="$PAIR/c5-saved-clone"
	[ -d "$CLONE" ] || bad "no clone in $PAIR"
	# No v2 daemon writes primary_default: admitted_checkout_role in
	# bauded/src/manager.rs of v2.8.1 and v2.9.0 gives an admitted main
	# checkout `main` (plan 26-06). Keep those release bytes, then give the
	# daemon row the role the TUI row has, so the daemon store holds an audit
	# id and the daemon launch route, GET /rows included, is exercised end to
	# end. v2-bytes is updated with it, so every backup comparison holds.
	mkdir -p "$PAIR/v2-release-bytes"
	cp "$PAIR/xdg/baude/state-$WS.json" "$PAIR/xdg/baude/daemon-state-$WS.json" "$PAIR/v2-release-bytes/" ||
		bad "cannot keep the release bytes"
	"$PY" -I -B -c 'import json, sys
path, key = sys.argv[1], int(sys.argv[2])
with open(path, "rb") as handle:
    doc = json.loads(handle.read())
hits = [r for r in doc["state"]["checkouts"] if r.get("key") == key and r.get("role") == "main"]
assert len(hits) == 1, "the daemon row is not a single main row"
hits[0]["role"] = "primary_default"
with open(path, "w") as handle:
    json.dump(doc, handle)' "$PAIR/xdg/baude/daemon-state-$WS.json" "$DAEMON_KEY" || bad "cannot set the daemon row role"
	cp "$PAIR/xdg/baude/daemon-state-$WS.json" "$PAIR/v2-bytes/" || bad "cannot update v2-bytes"
	say "pair $name: tui_key=$TUI_KEY daemon_key=$DAEMON_KEY"
}

# launch_tui <pair> <obs dir>: the HEAD TUI from the clone, quit once the
# migration notice is drawn; its notice line is saved as the owner copies it.
launch_tui() {
	local P=$1 obs=$2 rc off
	(cd "$CLONE" && lenv "$P" "$PY" -I -B "$DRIVE" "$HEAD_DIR/bin/baude" "$CLONE" "$obs/tui" \
		quit --wait-first 'backup at' --deadline 60) >"$LOGS/${P##*/}-tui.log" 2>&1
	rc=$?
	echo "--- tui ${P##*/}: drive_tui exit $rc, marks: $(tr '\n' ' ' <"$obs/tui.marks")"
	[ $rc -eq 0 ] || bad "the HEAD TUI run failed for ${P##*/}"
	off=$(sed -n 's/^before_quit=//p' "$obs/tui.marks" | head -n 1)
	"$PY" -I -B "$SCREEN" "$obs/tui.raw" 50 300 "${off:-0}" >"$obs/tui.screen" || bad "screen replay failed"
	grep -F 'backup at' "$obs/tui.screen" | head -n 1 | sed 's/^ *//; s/ *$//' >"$obs/notice-state-$WS.json.txt"
	chmod 600 "$obs/notice-state-$WS.json.txt" "$obs"/tui.*
	[ -s "$obs/notice-state-$WS.json.txt" ] || bad "no notice line on the HEAD TUI screen"
}

launch_daemon() { # launch_daemon <pair> <obs dir>
	local P=$1 obs=$2 rc
	(cd "$CLONE" && lenv "$P" bash "$CAPTURE" "$HEAD_DIR/bin/bauded" "$obs" "daemon-$WS") \
		>"$LOGS/${P##*/}-capture.log" 2>&1
	rc=$?
	echo "--- capture ${P##*/}: exit $rc"
	sed 's/^/    /' "$LOGS/${P##*/}-capture.log"
	[ $rc -eq 0 ] && grep -qxF "capture: PASS daemon-$WS" "$LOGS/${P##*/}-capture.log" ||
		bad "live-daemon-capture.sh failed for ${P##*/}"
}

# rows_line <rows.json>: the clone's GET /rows entry in observed.txt grammar,
# without the id.
ROWS_PY='import json, sys
with open(sys.argv[1], "rb") as handle:
    body = json.loads(handle.read())
hits = [e for e in body.get("repositories", []) if e.get("display_name") == "c5-saved-clone"]
assert len(hits) == 1, "no single c5-saved-clone entry"
e = hits[0]
d = e.get("default") or {}
m = e.get("migration") or {}
why = "yes" if (d.get("reason") or m.get("reason")) else "no"
print("default=%s branch=%s migration=%s why=%s" % (
    d.get("state") if e.get("default") else "none", d.get("branch") or "-",
    m.get("state") if e.get("migration") else "none", why))'

rows_line() { "$PY" -I -B -c "$ROWS_PY" "$1"; }

# prepare <pair> <priv> <expect> <dispositions...>: baseline, dispositions,
# archive and before for one pair, before in the pair's environment.
prepare() {
	local P=$1 priv=$2 expect=$3 name=${1##*/}
	shift 3
	mkdir -m 700 -p "$priv"
	ck "$name-baseline" "$P" baseline --config "$P/xdg/baude" --private "$priv" \
		--md "$LOGS/$name-baseline.md" --rehearsal
	expect_pass "$name-baseline" "baseline: PASS"
	printf '%s\n' "$@" >"$priv/dispositions.txt"
	chmod 600 "$priv/dispositions.txt"
	ck "$name-archive" "$P" archive --config "$P/xdg/baude" --dir "$P/backup" --create \
		--private "$priv" --rehearsal
	expect_pass "$name-archive" "archive: PASS"
	ck "$name-before" "$P" before --config "$P/xdg/baude" --audit "$priv/audit-baseline.json" \
		--dispositions "$priv/dispositions.txt" --tui-binary "$HEAD_DIR/bin/baude" \
		--daemon-binary "$HEAD_DIR/bin/bauded" --workspaces $WS --out "$priv/before.json" \
		--expect-audit "$expect" --private "$priv" --rehearsal
}

# judge <step> <pair> <priv> <files> [after args...]
judge() {
	local step=$1 P=$2 priv=$3 files=$4
	shift 4
	ck "$step" "$P" after --config "$P/xdg/baude" --before "$priv/before.json" --files "$files" \
		--observed "$priv/observed/observed.txt" --captures "$priv/observed" \
		--private-log "$priv/after-private.log" --private "$priv" --rehearsal "$@"
}

# --- builds ---------------------------------------------------------------------

c5 build-v2.9.0 build v2.9.0 || bad "c5.sh build v2.9.0 failed"
c5 head head || bad "c5.sh head failed"
HEAD_DIR=$(tail -n 1 "$LOGS/head.log")
[ -x "$HEAD_DIR/bin/baude" ] && [ -x "$HEAD_DIR/bin/bauded" ] || bad "no HEAD build at $HEAD_DIR"

# --- section moved ----------------------------------------------------------------

say "section moved"
new_pair rehearsal-moved
MOVED=$PAIR
MOVED_CLONE=$CLONE
MT=$TUI_KEY
MD=$DAEMON_KEY
MP="$PRIVATE/moved"

# The release-written pair alone: its daemon file holds a main row, so only the
# TUI file holds a candidate.
mkdir -m 700 -p "$PRIVATE/moved-release"
ck moved-baseline-release "$MOVED" baseline --config "$MOVED/v2-release-bytes" \
	--private "$PRIVATE/moved-release" --md "$LOGS/moved-release.md" --rehearsal
expect_pass moved-baseline-release "baseline: PASS"
[ "$(ids_of moved-baseline-release)" = "state-$WS.json:$MT" ] ||
	bad "the release-written pair lists $(ids_of moved-baseline-release), expected only the TUI id"

prepare "$MOVED" "$MP" 2 "daemon-state-$WS.json:$MD audit" "state-$WS.json:$MT audit"
[ "$(ids_of rehearsal-moved-baseline)" = "daemon-state-$WS.json:$MD state-$WS.json:$MT" ] ||
	bad "baseline listed $(ids_of rehearsal-moved-baseline), expected both ids"
expect_pass rehearsal-moved-before "before: PASS" "launch: daemon-state-$WS.json,state-$WS.json" \
	"observe: state-$WS.json:$MT" "capture: daemon-state-$WS.json"

launch_tui "$MOVED" "$MP/observed"
launch_daemon "$MOVED" "$MP/observed"
MOVED_ROWS=$(rows_line "$MP/observed/daemon-$WS.rows.json") || bad "cannot read the clone's GET /rows entry"
echo "GET /rows, the clone: $MOVED_ROWS"
[ "$MOVED_ROWS" = "default=not_created branch=main migration=none why=no" ] ||
	bad "the clone's GET /rows entry is not not_created on main"
# The TUI's i modal draws the same describe_default value for the same
# repository and facts, so its observation line is the daemon's.
echo "state-$WS.json:$MT $MOVED_ROWS" >"$MP/observed/observed.txt"
chmod 600 "$MP/observed/observed.txt"

judge moved-after "$MOVED" "$MP" "daemon-state-$WS.json,state-$WS.json"
expect_pass moved-after "live check: PASS" "PASS verdict state-$WS.json:$MT not-created" \
	"PASS verdict daemon-state-$WS.json:$MD not-created"

# A rerun of baseline on the same schema 3 bytes reassigns nothing.
mkdir -m 700 -p "$PRIVATE/moved-rerun"
ck moved-baseline-rerun "$MOVED" baseline --config "$MOVED/v2-bytes" --private "$PRIVATE/moved-rerun" \
	--md "$LOGS/moved-rerun.md" --rehearsal
expect_pass moved-baseline-rerun "baseline: PASS"
[ "$(ids_of moved-baseline-rerun)" = "$(ids_of rehearsal-moved-baseline)" ] ||
	bad "the rerun listed $(ids_of moved-baseline-rerun), not $(ids_of rehearsal-moved-baseline)"
say "the rerun lists the same ids: $(ids_of moved-baseline-rerun)"
ck moved-baseline-again "$MOVED" baseline --config "$MOVED/v2-bytes" --private "$MP" \
	--md "$LOGS/moved-again.md" --rehearsal
expect_fail moved-baseline-again baseline-exists


# --- helpers for the damage sections -------------------------------------------------

# Scratch Git for the clones: never the owner's configuration or hooks.
sgit() { GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git "$@"; }

flip_byte() { # flip_byte <file>: replace the middle byte with a different one
	"$PY" -I -B -c 'import sys
path = sys.argv[1]
with open(path, "rb") as handle:
    data = bytearray(handle.read())
i = len(data) // 2
data[i] = ord("a") if data[i] != ord("a") else ord("b")
with open(path, "wb") as handle:
    handle.write(bytes(data))' "$1" || bad "cannot change a byte of $1"
}

# --- section self-test ----------------------------------------------------------------

say "section self-test"
penv "$MOVED" "$PY" -I -B "$CHECK" verdict-self-test --pair "$MOVED" >"$LOGS/self-test.log" 2>&1
rc=$?
echo "--- self-test: exit $rc"
sed 's/^/    /' "$LOGS/self-test.log"
[ $rc -eq 0 ] && grep -qxF "verdict-self-test: PASS kinds=8 refusals=10" "$LOGS/self-test.log" ||
	bad "verdict-self-test did not pass with kinds=8 refusals=10"

# --- section unresolved ---------------------------------------------------------------

say "section unresolved"
new_pair rehearsal-unresolved
UNRES=$PAIR
UT=$TUI_KEY
UD=$DAEMON_KEY
UP="$PRIVATE/unresolved"
# The build finds no default: no recorded origin/HEAD and no origin/main.
sgit -C "$CLONE" remote set-head origin -d || bad "set-head -d failed"
sgit -C "$CLONE" update-ref -d refs/remotes/origin/main || bad "update-ref -d failed"
prepare "$UNRES" "$UP" 2 "daemon-state-$WS.json:$UD audit" "state-$WS.json:$UT audit"
expect_pass rehearsal-unresolved-before "before: PASS" "launch: daemon-state-$WS.json,state-$WS.json"
launch_tui "$UNRES" "$UP/observed"
launch_daemon "$UNRES" "$UP/observed"
UNRES_ROWS=$(rows_line "$UP/observed/daemon-$WS.rows.json") || bad "cannot read the clone's GET /rows entry"
echo "GET /rows, the clone: $UNRES_ROWS"
case "$UNRES_ROWS" in
"default=unresolved branch=- "*" why=yes") ;;
*) bad "the clone's GET /rows entry is not unresolved with a reason" ;;
esac
echo "state-$WS.json:$UT default=unresolved branch=- migration=left why=yes" >"$UP/observed/observed.txt"
chmod 600 "$UP/observed/observed.txt"
judge unresolved-after "$UNRES" "$UP" "daemon-state-$WS.json,state-$WS.json"
expect_pass unresolved-after "live check: PASS" "PASS verdict state-$WS.json:$UT unresolved" \
	"PASS verdict daemon-state-$WS.json:$UD unresolved" "PASS clause daemon-state-$WS.json:$UD"

# --- section read-only ----------------------------------------------------------------

say "section read-only"
RO="$ROOT/rehearsal-readonly"
[ -e "$RO" ] && chmod -R u+w "$RO"
rm -rf "$RO"
mkdir -p "$RO" && cp -Rp "$MOVED/xdg/baude" "$RO/baude" || bad "cannot copy the migrated config"
chmod -R a-w "$RO"
ck readonly-after "$MOVED" after --config "$RO/baude" --before "$MP/before.json" \
	--files "daemon-state-$WS.json,state-$WS.json" --observed "$MP/observed/observed.txt" \
	--captures "$MP/observed" --private-log "$MP/readonly-private.log" --private "$MP" --rehearsal
expect_pass readonly-after "live check: PASS"
chmod -R u+w "$RO" && rm -rf "$RO"

# --- section rejudge ------------------------------------------------------------------

say "section rejudge"
MFILES="daemon-state-$WS.json,state-$WS.json"
judge rejudge-snapshot "$MOVED" "$MP" "$MFILES" --snapshot "$MP/after-snapshot"
expect_pass rejudge-snapshot "live check: PASS" "PASS snapshot"
sgit -C "$MOVED_CLONE" branch rehearsal-after-snapshot || bad "cannot create the branch"
judge rejudge-pass "$MOVED" "$MP" "$MFILES" --rejudge "$MP/after-snapshot"
sgit -C "$MOVED_CLONE" branch -D -q rehearsal-after-snapshot || bad "cannot delete the branch"
expect_pass rejudge-pass "live check: PASS" "rejudge"
flip_byte "$MP/after-snapshot/state/state-$WS.json.schema3.bak"
judge rejudge-damaged "$MOVED" "$MP" "$MFILES" --rejudge "$MP/after-snapshot"
expect_fail rejudge-damaged "backup-equals-tarball state-$WS.json"

# --- section damage -------------------------------------------------------------------

say "section damage"
DC=""
DP=""
dcase() { # dcase <case>: fresh copies of the migrated config and the private records
	DC="$ROOT/rehearsal-damage/$1/baude"
	DP="$PRIVATE/damage-$1"
	rm -rf "$ROOT/rehearsal-damage/$1" "$DP"
	mkdir -p "$ROOT/rehearsal-damage/$1" && cp -Rp "$MOVED/xdg/baude" "$DC" || bad "cannot copy the config"
	mkdir -m 700 -p "$DP" && cp -p "$MP/before.json" "$DP/" && cp -Rp "$MP/observed" "$DP/observed" ||
		bad "cannot copy the private records"
	rm -f "$DP/observed/observed.template.txt"
}
djudge() { # djudge <case> <files>
	ck "damage-$1" "$MOVED" after --config "$DC" --before "$DP/before.json" --files "$2" \
		--observed "$DP/observed/observed.txt" --captures "$DP/observed" \
		--private-log "$DP/after-private.log" --private "$DP" --rehearsal
}

dcase backup-bytes
flip_byte "$DC/state-$WS.json.schema3.bak"
djudge backup-bytes "$MFILES"
expect_fail damage-backup-bytes "backup-equals-tarball state-$WS.json"

dcase backup-deleted
rm -f "$DC/state-$WS.json.schema3.bak"
djudge backup-deleted "$MFILES"
expect_fail damage-backup-deleted "backup-present state-$WS.json"

dcase temp
: >"$DC/.state-$WS.json.schema4.tmp-rehearsal"
djudge temp "$MFILES"
expect_fail damage-temp "no-temp state-$WS.json"

dcase stray-branch
sgit -C "$MOVED_CLONE" branch rehearsal-stray || bad "cannot create the branch"
djudge stray-branch "$MFILES"
sgit -C "$MOVED_CLONE" branch -D -q rehearsal-stray || bad "cannot delete the branch"
expect_fail damage-stray-branch git-unchanged

dcase head
MOVED_BRANCH=$(sgit -C "$MOVED_CLONE" symbolic-ref --short HEAD) || bad "the clone is detached"
sgit -C "$MOVED_CLONE" switch -q -c rehearsal-head || bad "cannot switch"
djudge head "$MFILES"
sgit -C "$MOVED_CLONE" switch -q "$MOVED_BRANCH" && sgit -C "$MOVED_CLONE" branch -D -q rehearsal-head ||
	bad "cannot restore the clone's branch"
expect_fail damage-head "head-unchanged state-$WS.json:$MT"

dcase files-short
djudge files-short "state-$WS.json"
expect_fail damage-files-short covered

dcase files-extra
djudge files-extra "$MFILES,state-other.json"
expect_fail damage-files-extra covered

dcase tarball
TB=$("$PY" -I -B -c 'import json, sys
with open(sys.argv[1], "rb") as handle:
    print(json.loads(handle.read())["tarball"])' "$DP/before.json")
[ -f "$TB" ] || bad "no tarball path in before.json"
mkdir -p "$ROOT/rehearsal-damage/tarball/src" "$ROOT/rehearsal-damage/tarball/recorded"
cp -Rp "$MOVED/v2-bytes" "$ROOT/rehearsal-damage/tarball/src/baude"
flip_byte "$ROOT/rehearsal-damage/tarball/src/baude/state-$WS.json"
NEWTB="$ROOT/rehearsal-damage/tarball/recorded/${TB##*/}"
/usr/bin/tar -czf "$NEWTB" -C "$ROOT/rehearsal-damage/tarball/src" baude || bad "cannot rebuild the tarball"
chmod 600 "$NEWTB"
"$PY" -I -B -c 'import json, sys
path, tarball = sys.argv[1], sys.argv[2]
with open(path, "rb") as handle:
    doc = json.loads(handle.read())
doc["tarball"] = tarball
with open(path, "w") as handle:
    json.dump(doc, handle, indent=2, sort_keys=True)' "$DP/before.json" "$NEWTB" || bad "cannot point before.json at the rebuilt tarball"
djudge tarball "$MFILES"
expect_fail damage-tarball "tarball-equals-before state-$WS.json"

dcase row-role
"$PY" -I -B -c 'import json, sys
path, key = sys.argv[1], int(sys.argv[2])
with open(path, "rb") as handle:
    doc = json.loads(handle.read())
hits = [r for r in doc["state"]["checkouts"] if r.get("key") == key]
assert len(hits) == 1
hits[0]["role"] = "primary_default"
with open(path, "w") as handle:
    json.dump(doc, handle)' "$DC/state-$WS.json" "$MT" || bad "cannot edit the row role"
djudge row-role "$MFILES"
expect_fail damage-row-role "verdict state-$WS.json:$MT"

dcase observed-line
: >"$DP/observed/observed.txt"
djudge observed-line "$MFILES"
expect_fail damage-observed-line "observed state-$WS.json:$MT"

dcase rows-deleted
rm -f "$DP/observed/daemon-$WS.rows.json"
djudge rows-deleted "$MFILES"
expect_fail damage-rows-deleted "observed daemon-state-$WS.json:$MD"

dcase notice-deleted
rm -f "$DP/observed/notice-state-$WS.json.txt"
djudge notice-deleted "$MFILES"
expect_fail damage-notice-deleted "notice state-$WS.json"

dcase log-line
grep -v '^state migration: ' "$MP/observed/daemon-$WS.err" >"$DP/observed/daemon-$WS.err"
djudge log-line "$MFILES"
expect_fail damage-log-line "notice daemon-state-$WS.json"

dcase notice-head
sed 's/^.*; backup at /state upgraded to schema 4; no default rows moved; backup at /' \
	"$MP/observed/notice-state-$WS.json.txt" >"$DP/observed/notice-state-$WS.json.txt"
grep -q '^state upgraded to schema 4; no default rows moved; backup at ' "$DP/observed/notice-state-$WS.json.txt" ||
	bad "the notice head was not rewritten"
djudge notice-head "$MFILES"
expect_fail damage-notice-head "notice state-$WS.json"

# --- section unlaunched ---------------------------------------------------------------

say "section unlaunched"
new_pair rehearsal-unlaunched
UL=$PAIR
LT=$TUI_KEY
LD=$DAEMON_KEY
LP="$PRIVATE/unlaunched"
prepare "$UL" "$LP" 1 "daemon-state-$WS.json:$LD exclude rehearsal-unlaunched" "state-$WS.json:$LT audit"
expect_pass rehearsal-unlaunched-before "before: PASS" "launch: state-$WS.json" "capture:"
launch_tui "$UL" "$LP/observed"
# The same release-written clone shape as the moved pair, whose GET /rows
# showed not_created on main for this repository.
echo "state-$WS.json:$LT default=not_created branch=main migration=none why=no" >"$LP/observed/observed.txt"
chmod 600 "$LP/observed/observed.txt"
printf ' ' >>"$UL/xdg/baude/daemon-state-$WS.json"
judge unlaunched-after "$UL" "$LP" "state-$WS.json"
expect_fail unlaunched-after "unlaunched-unchanged daemon-state-$WS.json" "PASS covered" \
	"PASS verdict state-$WS.json:$LT not-created"

# --- section stale --------------------------------------------------------------------

say "section stale"
new_pair rehearsal-stale
ST=$PAIR
SP="$PRIVATE/stale"
prepare "$ST" "$SP" 2 "daemon-state-$WS.json:$DAEMON_KEY audit" "state-$WS.json:$TUI_KEY audit"
expect_pass rehearsal-stale-before "before: PASS"
# A byte lands after `before` and before the launch.
printf ' ' >>"$ST/xdg/baude/state-$WS.json"
launch_tui "$ST" "$SP/observed"
launch_daemon "$ST" "$SP/observed"
STALE_ROWS=$(rows_line "$SP/observed/daemon-$WS.rows.json") || bad "cannot read the clone's GET /rows entry"
echo "state-$WS.json:$TUI_KEY $STALE_ROWS" >"$SP/observed/observed.txt"
chmod 600 "$SP/observed/observed.txt"
judge stale-after "$ST" "$SP" "daemon-state-$WS.json,state-$WS.json"
expect_fail stale-after "backup-equals-tarball state-$WS.json"

# --- section dispositions -------------------------------------------------------------

say "section dispositions"
DQ="$ROOT/rehearsal-dispositions"
rm -rf "$DQ"
mkdir -p "$DQ/home" "$DQ/data" "$DQ/xdg" && cp -Rp "$MOVED/v2-bytes" "$DQ/xdg/baude" || bad "cannot build the copy"
DQP="$PRIVATE/dispositions"
mkdir -m 700 -p "$DQP"
TBM=$(cat "$MP/tarball.txt")
dq() { # dq <case> <expect> <dispositions lines...>
	local name=$1 expect=$2
	shift 2
	printf '%s\n' "$@" >"$DQP/$name.txt"
	ck "dispositions-$name" "$DQ" before --config "$DQ/xdg/baude" --audit "$MP/audit-baseline.json" \
		--dispositions "$DQP/$name.txt" --tui-binary "$HEAD_DIR/bin/baude" \
		--daemon-binary "$HEAD_DIR/bin/bauded" --workspaces $WS --out "$DQP/before-$name.json" \
		--tarball "$TBM" --expect-audit "$expect" --private "$DQP" --rehearsal
}
dq missing-line 2 "state-$WS.json:$MT audit"
expect_fail dispositions-missing-line "dispositions daemon-state-$WS.json:$MD"
dq question 2 "daemon-state-$WS.json:$MD ?" "state-$WS.json:$MT audit"
expect_fail dispositions-question "dispositions daemon-state-$WS.json:$MD"
dq count 3 "daemon-state-$WS.json:$MD audit" "state-$WS.json:$MT audit"
expect_fail dispositions-count "dispositions audit-count"
"$PY" -I -B -c 'import json, sys
path, key = sys.argv[1], int(sys.argv[2])
with open(path, "rb") as handle:
    doc = json.loads(handle.read())
doc["state"]["checkouts"] = [r for r in doc["state"]["checkouts"] if r.get("key") != key]
with open(path, "w") as handle:
    json.dump(doc, handle)' "$DQ/xdg/baude/state-$WS.json" "$MT" || bad "cannot delete the audited row"
dq row-gone 2 "daemon-state-$WS.json:$MD audit" "state-$WS.json:$MT audit"
expect_fail dispositions-row-gone "missing state-$WS.json:$MT"

# --- section preflight ----------------------------------------------------------------

say "section preflight"
PF="$ROOT/rehearsal-preflight"
rm -rf "$PF"
mkdir -p "$PF/home" "$PF/data" "$PF/xdg/baude" "$PF/bin" || bad "cannot build the preflight scratch"
printf 'scratch binary\n' >"$PF/bin/baude"
PFSHA=$(shasum -a 256 "$PF/bin/baude" | cut -d' ' -f1)
pf() { # pf <step> <args...>: preflight on the scratch config
	local step=$1
	shift
	ck "$step" "$PF" preflight --config "$PF/xdg/baude" --workspaces $WS --binary "$PF/bin/baude" "$@"
}
pf preflight-clean --sha256 "$PFSHA" --rehearsal
expect_pass preflight-clean "preflight: PASS" "PASS xdg" "PASS daemon-url-env" "PASS auto-daemon-env" \
	"PASS config-daemon-url" "PASS config-auto-daemon" "PASS workspace-daemon-url $WS" "PASS binary"
CK_ENV=(BAUDE_DAEMON_URL=http://secret-url-probe)
pf preflight-daemon-url-env --sha256 "$PFSHA" --rehearsal
CK_ENV=()
expect_fail preflight-daemon-url-env daemon-url-env
CK_ENV=(BAUDE_AUTO_DAEMON=1)
pf preflight-auto-daemon-env --sha256 "$PFSHA" --rehearsal
CK_ENV=()
expect_fail preflight-auto-daemon-env auto-daemon-env
printf '{"daemon_url": "http://secret-url-probe"}\n' >"$PF/xdg/baude/config.json"
pf preflight-config-daemon-url --sha256 "$PFSHA" --rehearsal
expect_fail preflight-config-daemon-url config-daemon-url
printf '{"auto_daemon": true, "editor_cmd": "secret-url-probe-editor"}\n' >"$PF/xdg/baude/config.json"
pf preflight-config-auto-daemon --sha256 "$PFSHA" --rehearsal
expect_fail preflight-config-auto-daemon config-auto-daemon
printf '{"workspaces": {"%s": {"daemon_url": "http://secret-url-probe-ws"}}}\n' "$WS" >"$PF/xdg/baude/config.json"
pf preflight-workspace-daemon-url --sha256 "$PFSHA" --rehearsal
expect_fail preflight-workspace-daemon-url "workspace-daemon-url $WS"
rm -f "$PF/xdg/baude/config.json"
pf preflight-binary --sha256 0000000000000000000000000000000000000000000000000000000000000000 --rehearsal
expect_fail preflight-binary binary
# Without --rehearsal, a scratch XDG_CONFIG_HOME is not the owner's.
pf preflight-xdg --sha256 "$PFSHA"
grep -qxF "FAIL xdg" "$LOGS/preflight-xdg.log" && [ "$CK_RC" -eq 1 ] || bad "preflight-xdg did not fail xdg"
say "preflight-xdg refused as expected: FAIL xdg"
# before repeats the preflight checks: on a schema 3 copy of the moved pair it
# passes, and under BAUDE_DAEMON_URL it fails the same check.
PB="$ROOT/rehearsal-preflight-before"
rm -rf "$PB"
mkdir -p "$PB/home" "$PB/data" "$PB/xdg" && cp -Rp "$MOVED/v2-bytes" "$PB/xdg/baude" || bad "cannot build the copy"
PBP="$PRIVATE/preflight-before"
mkdir -m 700 -p "$PBP"
printf '%s\n' "daemon-state-$WS.json:$MD audit" "state-$WS.json:$MT audit" >"$PBP/dispositions.txt"
pb() { # pb <step>
	ck "$1" "$PB" before --config "$PB/xdg/baude" --audit "$MP/audit-baseline.json" \
		--dispositions "$PBP/dispositions.txt" --tui-binary "$HEAD_DIR/bin/baude" \
		--daemon-binary "$HEAD_DIR/bin/bauded" --workspaces $WS --out "$PBP/before-$1.json" \
		--tarball "$TBM" --expect-audit 2 --private "$PBP" --rehearsal
}
pb before-clean-env
expect_pass before-clean-env "before: PASS"
CK_ENV=(BAUDE_DAEMON_URL=http://secret-url-probe)
pb before-daemon-url-env
CK_ENV=()
expect_fail before-daemon-url-env daemon-url-env
if grep -l 'secret-url-probe' "$LOGS"/preflight-*.log "$LOGS"/before-*.log; then
	bad "a planted environment or config value was printed"
fi
say "no preflight or before output holds a planted value"

# --- section destination --------------------------------------------------------------

say "section destination"
DS="$ROOT/rehearsal-destination"
rm -rf "$DS"
mkdir -p "$DS/home" "$DS/data" "$DS/xdg" "$DS/denied" || bad "cannot build the destination scratch"
ck destination-fresh "$DS" destination --dir "$DS/fresh" --create --rehearsal
expect_pass destination-fresh "destination: PASS"
[ "$(stat -f '%Lp' "$DS/fresh")" = 700 ] || bad "the created directory is not mode 0700"
say "destination-fresh created mode $(stat -f '%Lp' "$DS/fresh")"
ck destination-denied "$DS" destination --dir "$DS/denied/inner" --create --deny-extra "$DS/denied" --rehearsal
expect_fail destination-denied destination-denied
[ ! -e "$DS/denied/inner" ] || bad "destination-denied created its target"
ln -s "$DS/denied" "$DS/link"
ck destination-link "$DS" destination --dir "$DS/link" --deny-extra "$DS/denied" --rehearsal
expect_fail destination-link destination-denied
ck destination-link-create "$DS" destination --dir "$DS/link/sub" --create --deny-extra "$DS/denied" --rehearsal
expect_fail destination-link-create destination-denied
[ ! -e "$DS/denied/sub" ] || bad "destination-link-create created its target"
printf 'a regular file\n' >"$DS/file"
DFSHA=$(shasum -a 256 "$DS/file" | cut -d' ' -f1)
ck destination-file "$DS" destination --dir "$DS/file" --create --rehearsal
expect_fail destination-file destination-not-dir
[ -f "$DS/file" ] && [ "$(shasum -a 256 "$DS/file" | cut -d' ' -f1)" = "$DFSHA" ] || bad "destination-file changed the file"
[ "$(ls -A "$DS/denied")" = "" ] || bad "a failing destination case created a file"
say "no failing destination case created anything"

# --- section archive ------------------------------------------------------------------

say "section archive"
AR="$ROOT/rehearsal-archive"
rm -rf "$AR"
mkdir -p "$AR/home" "$AR/data" "$AR/xdg" "$AR/denied" && cp -Rp "$MOVED/v2-bytes" "$AR/xdg/baude" ||
	bad "cannot build the archive scratch"
mkdir -m 700 "$AR/dest"
ARP="$PRIVATE/archive"
mkdir -m 700 -p "$ARP"
ar() { # ar <step> <args...>
	local step=$1
	shift
	ck "$step" "$AR" archive --private "$ARP" --rehearsal "$@"
}
printf 'planted target\n' >"$AR/target"
TSHA=$(shasum -a 256 "$AR/target" | cut -d' ' -f1)
ln -s "$AR/target" "$AR/dest/planted.tgz"
ar archive-planted --config "$AR/xdg/baude" --dir "$AR/dest" --name planted.tgz
expect_fail archive-planted archive-exists
[ -L "$AR/dest/planted.tgz" ] && [ "$(readlink "$AR/dest/planted.tgz")" = "$AR/target" ] &&
	[ "$(shasum -a 256 "$AR/target" | cut -d' ' -f1)" = "$TSHA" ] || bad "the planted link or its target changed"
printf 'taken\n' >"$AR/dest/taken.tgz"
KSHA=$(shasum -a 256 "$AR/dest/taken.tgz" | cut -d' ' -f1)
ar archive-taken --config "$AR/xdg/baude" --dir "$AR/dest" --name taken.tgz
expect_fail archive-taken archive-exists
[ "$(shasum -a 256 "$AR/dest/taken.tgz" | cut -d' ' -f1)" = "$KSHA" ] || bad "taken.tgz changed"
ar archive-tar --config "$AR/no-such-dir/baude" --dir "$AR/dest" --name broken.tgz
expect_fail archive-tar archive-tar
[ ! -e "$AR/dest/broken.tgz" ] && [ ! -L "$AR/dest/broken.tgz" ] || bad "archive-tar left a partial file"
ar archive-denied --config "$AR/xdg/baude" --dir "$AR/denied/dest" --create --deny-extra "$AR/denied"
expect_fail archive-denied destination-denied
[ "$(ls -A "$AR/denied")" = "" ] || bad "archive-denied created something"
[ ! -e "$ARP/tarball.txt" ] || bad "a failing archive wrote tarball.txt"
ar archive-clean --config "$AR/xdg/baude" --dir "$AR/dest" --name clean.tgz
expect_pass archive-clean "archive: PASS" "PASS archive-exclusive" "PASS archive-member state-$WS.json"
[ "$(stat -f '%Lp' "$AR/dest/clean.tgz")" = 600 ] || bad "clean.tgz is not mode 0600"
/usr/bin/tar -tzf "$AR/dest/clean.tgz" | grep -qxF "baude/state-$WS.json" || bad "clean.tgz lacks baude/state-$WS.json"
[ "$(cat "$ARP/tarball.txt")" = "$(cd "$AR/dest" && pwd -P)/clean.tgz" ] || bad "tarball.txt does not hold the path"
say "archive-clean: mode 600, lists baude/state-$WS.json, tarball.txt holds its path"

echo "rehearsal: PASS"
