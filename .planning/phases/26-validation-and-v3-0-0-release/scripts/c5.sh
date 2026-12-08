#!/usr/bin/env bash
# Phase 26 criterion 5: released baude refuses a state file the 3.0 migration
# wrote.
#
# usage: bash c5.sh build <tag> | head | pair <tag> | pair-v2 <tag> | pair-v3 <tag>
#                  | refuse <tag>
#
# Root:  ${C5_ROOT:-${TMPDIR:-/tmp}/baude-c5}; refused inside this repository
#        or under $HOME/.config. Pair: <root>/${C5_PAIR:-pair-<tag>}.
#        C5_REPO names the repository, default the one holding this script.
#
# Builds are keyed by the commit they came from, never by version string: the
# 3.0 candidate and v2.9.0 both report 2.9.0. <root>/<tag>/BUILT_FROM and
# <root>/head-<12>/BUILT_FROM hold the source commit. Sources come from
# `git archive`, so this repository's worktree list never changes, and cargo
# runs --locked --offline, so nothing is downloaded.
#
# Every binary runs under `env -i` with HOME, XDG_CONFIG_HOME, XDG_DATA_HOME and
# CLAUDE_CONFIG_DIR in scratch and BAUDE_WORKSPACE=c5, so BAUDE_DAEMON_URL and
# BAUDE_AUTO_DAEMON are unset and no config file exists: nothing reads or
# writes ~/.config/baude. Daemons bind a free 127.0.0.1 port; 8642 and 8643,
# the owner's daemon ports, are refused. Each refuse run uses a
# fresh run directory, and no lock file is ever deleted to make a run work.
#
# Runtime markers: each binary invocation that claims a runtime gets its own
# session command <dir>/bin/agent-mark-<step>, which appends one tab-separated
# `<pid> <lstart> <cwd>` line to <dir>/marks/<step>.log and then execs
# `sleep 600`. Quit and SIGINT wait for that invocation's own line. Cleanup
# signals a recorded pid only while `ps -o lstart=,comm=` still shows the
# recorded start time and `sleep`, never a bare historical pid.
#
# A subcommand prints one PASS or FAIL line per observation and exits 0 only
# when every observation passed.
set -u

die() { echo "c5: $*" >&2; exit 2; }

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P) || die "cannot resolve the script directory"
REPO=${C5_REPO:-$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel 2>/dev/null)}
[ -n "$REPO" ] || die "cannot find the repository; set C5_REPO"
REPO=$(cd "$REPO" && pwd -P) || die "cannot resolve $REPO"
git -C "$REPO" rev-parse --git-dir >/dev/null 2>&1 || die "$REPO is not a Git repository"

WS=c5
REFUSED_PORTS="8642 8643"
MODAL_TITLE='new session — repo path or github url'
V29_REFUSAL='State is not safely saved. Repair the named state file, save, then retry; no lifecycle action was started.'
SWITCH_BRANCH=claude/deps-sweep-in-range
CLONE_NAME=c5-saved-clone

# --- root guard -------------------------------------------------------------

HOME_P=$(cd "$HOME" 2>/dev/null && pwd -P) || HOME_P=$HOME
CONFIG_P=$(cd "$HOME/.config" 2>/dev/null && pwd -P) || CONFIG_P=$HOME/.config

guard_root() {
	case "$1/" in
	"$REPO"/* | "$REPO/") die "root $1 is inside the repository $REPO" ;;
	"$HOME/.config"/* | "$HOME_P/.config"/* | "$CONFIG_P"/*) die "root $1 is under \$HOME/.config" ;;
	esac
}

ROOT_IN=${C5_ROOT:-${TMPDIR:-/tmp}/baude-c5}
case "$ROOT_IN" in /*) ;; *) die "C5_ROOT must be an absolute path" ;; esac
guard_root "${ROOT_IN%/}"
mkdir -p "$ROOT_IN" || die "cannot create $ROOT_IN"
ROOT=$(cd "$ROOT_IN" && pwd -P) || die "cannot resolve $ROOT_IN"
guard_root "$ROOT"

# --- tools ------------------------------------------------------------------

PY=$(command -v python3) || die "python3 not found"
PY=$("$PY" -I -c 'import os, sys; print(os.path.realpath(sys.executable))') || die "cannot resolve python3"
env -i PATH=/usr/bin:/bin "$PY" -I -c 'import pty, select' || die "$PY does not run under env -i"
DRIVE="$SCRIPT_DIR/drive_tui.py"
SCREEN="$SCRIPT_DIR/screen.py"
[ -f "$DRIVE" ] && [ -f "$SCREEN" ] || die "drive_tui.py and screen.py must sit beside c5.sh"

FAILS=0
pass() { echo "PASS $*"; }
fail() { echo "FAIL $*"; FAILS=$((FAILS + 1)); }
check() { # check <label> <command...>: PASS when the command exits 0
	local label=$1
	shift
	if "$@"; then pass "$label"; else fail "$label"; fi
}

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
tag_commit() { git -C "$REPO" rev-parse --verify --quiet "$1^{commit}"; }
# Scratch repositories never read the owner's Git configuration or hooks.
sgit() { GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -c commit.gpgsign=false -c init.defaultBranch=main "$@"; }

# --- builds -----------------------------------------------------------------

TAGDIR=""
build_tag() { # build_tag <tag>: sets TAGDIR
	local tag=$1 commit dir started
	commit=$(tag_commit "$tag") || die "no such tag $tag"
	dir="$ROOT/$tag"
	TAGDIR=$dir
	if [ -f "$dir/BUILT_FROM" ] && [ "$(cat "$dir/BUILT_FROM")" = "$commit" ] &&
		[ -x "$dir/target/release/baude" ] && [ -x "$dir/target/release/bauded" ]; then
		echo "build $tag: reusing $dir, BUILT_FROM $commit"
		return 0
	fi
	rm -f "$dir/BUILT_FROM"
	rm -rf "$dir/src"
	mkdir -p "$dir/src" || die "cannot create $dir/src"
	git -C "$REPO" archive --format=tar "$commit" | tar -x -C "$dir/src" || die "git archive $tag failed"
	started=$(date +%s)
	echo "build $tag: cargo build --locked --offline --release from $commit"
	(cd "$dir/src" && CARGO_TARGET_DIR="$dir/target" cargo build --locked --offline --release -p baude -p bauded) \
		>"$dir/build.log" 2>&1
	local rc=$?
	[ $rc -eq 0 ] || die "build $tag failed, exit $rc; see $dir/build.log"
	echo "$commit" >"$dir/BUILT_FROM"
	echo "build $tag: exit 0 in $(($(date +%s) - started)) s, BUILT_FROM $commit"
}

HEADDIR=""
build_head() { # build_head: sets HEADDIR
	local dirty commit dir started rc
	dirty=$(git -C "$REPO" status --porcelain) || die "git status failed"
	[ -z "$dirty" ] || die "the working tree is not clean; commit or remove changes before building HEAD"
	commit=$(git -C "$REPO" rev-parse HEAD) || die "no HEAD"
	dir="$ROOT/head-${commit:0:12}"
	HEADDIR=$dir
	if [ -f "$dir/BUILT_FROM" ] && [ "$(cat "$dir/BUILT_FROM")" = "$commit" ] &&
		[ -x "$dir/bin/baude" ] && [ -x "$dir/bin/bauded" ]; then
		echo "head: reusing $dir, BUILT_FROM $commit"
		return 0
	fi
	rm -f "$dir/BUILT_FROM"
	rm -rf "$dir/src" "$dir/bin"
	mkdir -p "$dir/src" "$dir/bin" || die "cannot create $dir"
	git -C "$REPO" archive --format=tar "$commit" | tar -x -C "$dir/src" || die "git archive HEAD failed"
	started=$(date +%s)
	echo "head: cargo build --locked --offline --release from $commit"
	(cd "$dir/src" && CARGO_TARGET_DIR="$ROOT/head-target" cargo build --locked --offline --release -p baude -p bauded) \
		>"$dir/build.log" 2>&1
	rc=$?
	[ $rc -eq 0 ] || die "HEAD build failed, exit $rc; see $dir/build.log"
	cp "$ROOT/head-target/release/baude" "$ROOT/head-target/release/bauded" "$dir/bin/" || die "copy failed"
	echo "$commit" >"$dir/BUILT_FROM"
	echo "head: exit 0 in $(($(date +%s) - started)) s, BUILT_FROM $commit"
}

# --- isolation ----------------------------------------------------------------

ENVA=()
set_env() { # set_env <base> <session command>
	local base=$1
	mkdir -p "$base/home/.claude" "$base/xdg/baude" "$base/data"
	# An empty .zshrc keeps the session gate's `zsh -il` from starting the new-user wizard.
	[ -e "$base/home/.zshrc" ] || : >"$base/home/.zshrc"
	ENVA=(PATH=/usr/bin:/bin TERM=xterm-256color HOME="$base/home" XDG_CONFIG_HOME="$base/xdg"
		XDG_DATA_HOME="$base/data" CLAUDE_CONFIG_DIR="$base/home/.claude" BAUDE_WORKSPACE=$WS
		BAUDE_CLAUDE_CMD="$2")
}

free_port() {
	local port
	port=$("$PY" -I -c 'import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])') || die "no free port"
	case " $REFUSED_PORTS " in *" $port "*) die "free port $port is one of the owner's daemon ports" ;; esac
	echo "$port"
}

write_marker() { # write_marker <dir> <step>: <dir>/bin/agent-mark-<step> -> <dir>/marks/<step>.log
	local dir=$1 step=$2
	mkdir -p "$dir/bin" "$dir/marks"
	local cmd="$dir/bin/agent-mark-$step" log="$dir/marks/$step.log"
	cat >"$cmd" <<EOF
#!/bin/bash
# Scratch session command for one c5 invocation, $step: record this process's
# pid, start time and cwd, tab-separated, then idle as the agent.
lstart=\$(/bin/ps -o lstart= -p \$\$)
printf '%s\t%s\t%s\n' "\$\$" "\$(echo \$lstart)" "\$(/bin/pwd -P)" >>'$log'
exec /bin/sleep 600
EOF
	chmod +x "$cmd"
}

marker_has() { # marker_has <log> <cwd>
	[ -f "$1" ] && awk -F'\t' -v cwd="$2" '$3 == cwd { found = 1 } END { exit !found }' "$1"
}

wait_marker() { # wait_marker <log> <cwd> <seconds>
	local end=$(($(date +%s) + $3))
	while [ "$(date +%s)" -lt "$end" ]; do
		marker_has "$1" "$2" && return 0
		sleep 0.2
	done
	marker_has "$1" "$2"
}

reap_marks() { # reap_marks <log>: signal only pids whose start time and command still match
	local log=$1 pid lstart cwd cur a b c d e comm
	[ -f "$log" ] || return 0
	while IFS=$'\t' read -r pid lstart cwd; do
		[ -n "$pid" ] || continue
		cur=$(ps -o lstart=,comm= -p "$pid" 2>/dev/null) || continue
		read -r a b c d e comm <<<"$cur"
		if [ "$a $b $c $d $e" = "$lstart" ] && [ "${comm##*/}" = sleep ]; then
			kill -TERM "$pid" 2>/dev/null && echo "reaped $pid from ${log##*/}"
		fi
	done <"$log"
}

TUI_RC=0
run_tui() { # run_tui <base> <cmd> <bin> <launch> <out> [drive_tui args...]
	local base=$1 cmd=$2 bin=$3 launch=$4 out=$5
	shift 5
	set_env "$base" "$cmd"
	(cd "$launch" && env -i "${ENVA[@]}" "$PY" -I -B "$DRIVE" "$bin" "$launch" "$out" "$@")
	TUI_RC=$?
	echo "tui ${out##*/}: drive_tui exit $TUI_RC"
}

mark() { # mark <marks file> <name>: the value, empty when absent
	sed -n "s/^$2=//p" "$1" | head -n 1
}

render() { # render <out prefix> <name>...: <out>.<name>.screen for each byte-offset mark
	local out=$1 name off
	shift
	for name in "$@"; do
		if [ "$name" = end ]; then
			off=$(wc -c <"$out.raw" | tr -d ' ')
		else
			off=$(mark "$out.marks" "$name")
		fi
		[ -n "$off" ] || off=0
		"$PY" -I -B "$SCREEN" "$out.raw" 50 300 "$off" >"$out.$name.screen"
	done
}

DPID=""
DPORT=""
DRC=""
start_daemon() { # start_daemon <base> <cmd> <bin> <cwd> <prefix>
	local base=$1 cmd=$2 bin=$3 cwd=$4 prefix=$5
	set_env "$base" "$cmd"
	DPORT=$(free_port) || exit 2
	(cd "$cwd" && exec env -i "${ENVA[@]}" "$bin" --bind "127.0.0.1:$DPORT" >"$prefix.out" 2>"$prefix.err") &
	DPID=$!
	echo "daemon ${prefix##*/}: pid $DPID on 127.0.0.1:$DPORT"
}

curl_local() { curl --noproxy '*' -s -m 5 "$@"; }

wait_sessions() { # wait_sessions <body file>: 200 on GET /sessions within 30 s
	local end=$(($(date +%s) + 30)) code
	while [ "$(date +%s)" -lt "$end" ]; do
		code=$(curl_local -o "$1" -w '%{http_code}' "http://127.0.0.1:$DPORT/sessions")
		[ "$code" = 200 ] && return 0
		kill -0 "$DPID" 2>/dev/null || return 1
		sleep 0.2
	done
	return 1
}

stop_daemon() { # SIGINT, wait at most 30 s, then SIGKILL; DRC is the exit
	kill -INT "$DPID" 2>/dev/null
	local end=$(($(date +%s) + 30))
	while kill -0 "$DPID" 2>/dev/null && [ "$(date +%s)" -lt "$end" ]; do sleep 0.2; done
	if kill -0 "$DPID" 2>/dev/null; then
		kill -KILL "$DPID" 2>/dev/null
		wait "$DPID" 2>/dev/null
		DRC=killed
	else
		wait "$DPID"
		DRC=$?
	fi
	echo "daemon pid $DPID: exit $DRC"
}

restored_count() { # restored_count <stdout file>
	sed -n 's/.*(\([0-9][0-9]*\) session(s) restored).*/\1/p' "$1" | head -n 1
}

make_probe_repo() { # make_probe_repo <dir>: one commit on main
	mkdir -p "$1" && sgit -C "$1" init -q -b main &&
		echo probe >"$1/README" && sgit -C "$1" add README &&
		sgit -C "$1" -c user.name=Test -c user.email=test@example.com commit -q -m probe
}

# The role each 2.x surface gives the clone's checkout. The TUI admits its
# launch directory as primary_default. The daemon never writes that role:
# `admitted_checkout_role` in bauded/src/manager.rs of both tags gives an
# admitted main checkout `main` and says "`PrimaryDefault` is never assigned
# here". The pair asserts what each release really wrote.
TUI_ROLE=primary_default
DAEMON_ROLE=main

# Reads a state file: prints `schema=<n>` and, for the checkout row with role
# <role> whose observed_path decodes to <clone>, `key=`, `role=`, `branch=` and
# `path=`.
STATE_PY='import json, sys
path, clone, role = sys.argv[1], sys.argv[2], sys.argv[3]
with open(path, "rb") as handle:
    doc = json.loads(handle.read())
print("schema=%s" % doc.get("schema_version"))
def decode(value):
    if isinstance(value, list):
        return bytes(value).decode("utf-8", "replace")
    return value if isinstance(value, str) else None
for row in (doc.get("state") or {}).get("checkouts") or []:
    if row.get("role") == role and decode(row.get("observed_path")) == clone:
        print("key=%s" % row.get("key"))
        print("role=%s" % row.get("role"))
        print("branch=%s" % row.get("observed_branch"))
        print("path=%s" % decode(row.get("observed_path")))
        break'

state_field() { # state_field <file> <clone> <role> <field>
	"$PY" -I -c "$STATE_PY" "$1" "$2" "$3" | sed -n "s/^$4=//p" | head -n 1
}

# Lists the cwd of every session GET /sessions returned.
SESSIONS_PY='import json, sys
with open(sys.argv[1], "rb") as handle:
    for entry in json.loads(handle.read() or b"[]"):
        print(entry.get("cwd", ""))'

sessions_list_cwd() { # sessions_list_cwd <body> <cwd>
	[ -s "$1" ] && "$PY" -I -c "$SESSIONS_PY" "$1" | grep -qxF -- "$2"
}

pair_dir() { echo "$ROOT/${C5_PAIR:-pair-$1}"; }

# --- pair: files a release wrote, then the 3.0 migration ----------------------

pair_v2() {
	local tag=$1 P CLONE bin
	build_tag "$tag"
	bin="$TAGDIR/target/release"
	P=$(pair_dir "$tag")
	case "$P" in "$ROOT"/?*) ;; *) die "pair directory $P is not under $ROOT" ;; esac
	rm -rf "$P"
	mkdir -p "$P" || die "cannot create $P"
	echo "pair-v2 $tag: $P"
	sgit init -q -b main "$P/upstream" &&
		echo upstream >"$P/upstream/README" && sgit -C "$P/upstream" add README &&
		sgit -C "$P/upstream" -c user.name=Test -c user.email=test@example.com commit -q -m upstream ||
		die "cannot build the upstream repository"
	(cd "$P" && sgit clone -q upstream "$CLONE_NAME") || die "clone failed"
	CLONE="$P/$CLONE_NAME"
	sgit -C "$CLONE" rev-parse --verify --quiet refs/remotes/origin/HEAD >/dev/null ||
		die "the clone has no refs/remotes/origin/HEAD"

	local step
	for step in tui1 daemon1 tui2 daemon2; do write_marker "$P" "$step"; done

	# 1. The release's TUI admits the clone and starts its session.
	run_tui "$P" "$P/bin/agent-mark-tui1" "$bin/baude" "$CLONE" "$P/tui1" \
		quit --wait-first "$CLONE_NAME" --wait-marker "$P/marks/tui1.log" "$CLONE"
	local tui1_rc=$TUI_RC
	reap_marks "$P/marks/tui1.log"

	# 2. The release's daemon admits the clone and starts its session.
	start_daemon "$P" "$P/bin/agent-mark-daemon1" "$bin/bauded" "$CLONE" "$P/daemon1"
	local d1_ok=1 post_code
	wait_sessions "$P/daemon1.sessions.json" || d1_ok=0
	post_code=$(curl_local -o "$P/daemon1.post.body" -w '%{http_code}' -X POST \
		-H 'Content-Type: application/json' --data "{\"repo\":\"$CLONE\"}" "http://127.0.0.1:$DPORT/sessions")
	echo "daemon1 POST /sessions: $post_code"
	wait_marker "$P/marks/daemon1.log" "$CLONE" 30 || d1_ok=0
	stop_daemon
	local d1_rc=$DRC
	reap_marks "$P/marks/daemon1.log"

	# 3. The checkout moves off its default branch, as the 2026-11-29 rows had.
	sgit -C "$CLONE" switch -q -c "$SWITCH_BRANCH" || die "switch failed"

	# 4. The release follows the switch: its TUI reopens its saved session.
	run_tui "$P" "$P/bin/agent-mark-tui2" "$bin/baude" "$CLONE" "$P/tui2" \
		quit --wait-first "$CLONE_NAME" --wait-marker "$P/marks/tui2.log" "$CLONE"
	local tui2_rc=$TUI_RC
	reap_marks "$P/marks/tui2.log"

	# 5. Its daemon restores its saved session.
	start_daemon "$P" "$P/bin/agent-mark-daemon2" "$bin/bauded" "$CLONE" "$P/daemon2"
	local d2_ok=1
	wait_sessions "$P/daemon2.sessions.json" || d2_ok=0
	wait_marker "$P/marks/daemon2.log" "$CLONE" 30 || d2_ok=0
	stop_daemon
	local d2_rc=$DRC
	reap_marks "$P/marks/daemon2.log"

	local S="$P/xdg/baude/state-$WS.json" D="$P/xdg/baude/daemon-state-$WS.json"
	echo "steps: tui1 drive=$tui1_rc daemon1 ready+marker=$d1_ok exit=$d1_rc post=$post_code" \
		"tui2 drive=$tui2_rc daemon2 ready+marker=$d2_ok exit=$d2_rc"
	check "pair-v2 steps: both TUI passes and both daemons ran clean" \
		test "$tui1_rc/$d1_ok/$d1_rc/$tui2_rc/$d2_ok/$d2_rc" = "0/1/0/0/1/0"

	# P1 raw schema 3 in both files.
	check "P1 state-$WS.json is raw schema 3" test "$(state_field "$S" "$CLONE" "$TUI_ROLE" schema)" = 3
	check "P1 daemon-state-$WS.json is raw schema 3" test "$(state_field "$D" "$CLONE" "$DAEMON_ROLE" schema)" = 3
	# P2 the clone's row on the switched branch in each file, in the role that surface writes.
	local tk tb dk db
	tk=$(state_field "$S" "$CLONE" "$TUI_ROLE" key)
	tb=$(state_field "$S" "$CLONE" "$TUI_ROLE" branch)
	dk=$(state_field "$D" "$CLONE" "$DAEMON_ROLE" key)
	db=$(state_field "$D" "$CLONE" "$DAEMON_ROLE" branch)
	echo "tui_key=$tk tui_branch=$tb"
	echo "daemon_key=$dk daemon_branch=$db"
	check "P2 state-$WS.json holds a $TUI_ROLE row for $CLONE_NAME on refs/heads/$SWITCH_BRANCH" \
		test -n "$tk" -a "$tb" = "refs/heads/$SWITCH_BRANCH"
	check "P2 daemon-state-$WS.json holds a $DAEMON_ROLE row for $CLONE_NAME on refs/heads/$SWITCH_BRANCH" \
		test -n "$dk" -a "$db" = "refs/heads/$SWITCH_BRANCH"
	# P3 the second daemon start restored the session and started its runtime.
	local n
	n=$(restored_count "$P/daemon2.out")
	echo "daemon2 stdout: $(head -n 1 "$P/daemon2.out")"
	check "P3 the second daemon start restored ${n:-no} session(s), at least 1" test "${n:-0}" -ge 1
	check "P3 marks/daemon2.log holds the clone's line" marker_has "$P/marks/daemon2.log" "$CLONE"
	# P4 the second TUI invocation reopened its own saved session before quit.
	check "P4 marks/tui2.log holds the clone's line" marker_has "$P/marks/tui2.log" "$CLONE"
	check "P4 the tui2 pass has marker_after and no timeout mark" \
		test -n "$(mark "$P/tui2.marks" marker_after)" -a -z "$(grep '^timeout_' "$P/tui2.marks")"
	echo "tui2 marks: $(tr '\n' ' ' <"$P/tui2.marks")"

	mkdir -p "$P/v2-bytes"
	cp "$S" "$D" "$P/v2-bytes/" || die "cannot copy the v2 files"
}

pair_v3() {
	local tag=$1 P CLONE S D tcommit
	tcommit=$(tag_commit "$tag") || die "no such tag $tag"
	build_head
	P=$(pair_dir "$tag")
	CLONE="$P/$CLONE_NAME"
	S="$P/xdg/baude/state-$WS.json"
	D="$P/xdg/baude/daemon-state-$WS.json"
	[ -f "$P/v2-bytes/state-$WS.json" ] && [ -f "$P/v2-bytes/daemon-state-$WS.json" ] ||
		die "pair-v3 needs pair-v2's v2-bytes in $P"
	echo "pair-v3 $tag: HEAD build $HEADDIR"

	run_tui "$P" true "$HEADDIR/bin/baude" "$CLONE" "$P/v3tui" quit --wait-first 'backup at'
	local tui_rc=$TUI_RC
	render "$P/v3tui" before_quit
	start_daemon "$P" true "$HEADDIR/bin/bauded" "$CLONE" "$P/v3daemon"
	local d_ok=1
	wait_sessions "$P/v3daemon.sessions.json" || d_ok=0
	stop_daemon
	local d_rc=$DRC
	check "pair-v3 steps: HEAD TUI drive exit $tui_rc, daemon ready $d_ok exit $d_rc" \
		test "$tui_rc/$d_ok/$d_rc" = "0/1/0"

	check "pair-v3 state-$WS.json is raw schema 4" test "$(state_field "$S" "$CLONE" "$TUI_ROLE" schema)" = 4
	check "pair-v3 daemon-state-$WS.json is raw schema 4" test "$(state_field "$D" "$CLONE" "$DAEMON_ROLE" schema)" = 4
	check "pair-v3 state-$WS.json.schema3.bak equals the v2 bytes" cmp -s "$S.schema3.bak" "$P/v2-bytes/state-$WS.json"
	check "pair-v3 daemon-state-$WS.json.schema3.bak equals the v2 bytes" \
		cmp -s "$D.schema3.bak" "$P/v2-bytes/daemon-state-$WS.json"
	local tmps
	tmps=$(ls -a "$P/xdg/baude" | grep -F '.tmp-')
	check "pair-v3 no .tmp- entry in xdg/baude" test -z "$tmps"
	check "pair-v3 the HEAD TUI pass has no timeout mark" test -z "$(grep '^timeout_' "$P/v3tui.marks")"
	local notice dlog
	notice=$(grep -F 'backup at' "$P/v3tui.before_quit.screen" | head -n 1 | sed 's/^ *//')
	dlog=$(grep '^state migration: ' "$P/v3daemon.err" | head -n 1)
	check "pair-v3 a rendered screen line contains 'backup at'" test -n "$notice"
	check "pair-v3 daemon stderr has a line starting 'state migration: '" test -n "$dlog"
	echo "tui notice: $notice"
	echo "daemon log: $dlog"

	{
		echo "tag=$tag"
		echo "tag_commit=$tcommit"
		echo "head_commit=$(cat "$HEADDIR/BUILT_FROM")"
		echo "v2_tui_sha256=$(sha "$P/v2-bytes/state-$WS.json")"
		echo "v2_daemon_sha256=$(sha "$P/v2-bytes/daemon-state-$WS.json")"
		echo "v4_tui_sha256=$(sha "$S")"
		echo "v4_daemon_sha256=$(sha "$D")"
	} >"$P/PAIR_FROM"
	echo "PAIR_FROM:"
	sed 's/^/  /' "$P/PAIR_FROM"
}

pair() {
	pair_v2 "$1"
	[ "$FAILS" -eq 0 ] || return 1
	pair_v3 "$1"
	[ "$FAILS" -eq 0 ]
}

# Reuse a pair only when PAIR_FROM matches the current tag commit, the current
# HEAD build commit and the files on disk; otherwise delete and rebuild it.
ensure_pair() { # ensure_pair <tag>: needs TAGDIR and HEADDIR
	local tag=$1 P want ok=1 key val
	P=$(pair_dir "$tag")
	if [ -f "$P/PAIR_FROM" ]; then
		want="tag=$tag
tag_commit=$(tag_commit "$tag")
head_commit=$(cat "$HEADDIR/BUILT_FROM")
v2_tui_sha256=$(sha "$P/v2-bytes/state-$WS.json" 2>/dev/null)
v2_daemon_sha256=$(sha "$P/v2-bytes/daemon-state-$WS.json" 2>/dev/null)
v4_tui_sha256=$(sha "$P/xdg/baude/state-$WS.json" 2>/dev/null)
v4_daemon_sha256=$(sha "$P/xdg/baude/daemon-state-$WS.json" 2>/dev/null)"
		[ "$(cat "$P/PAIR_FROM")" = "$want" ] || ok=0
		cmp -s "$P/xdg/baude/state-$WS.json.schema3.bak" "$P/v2-bytes/state-$WS.json" || ok=0
		cmp -s "$P/xdg/baude/daemon-state-$WS.json.schema3.bak" "$P/v2-bytes/daemon-state-$WS.json" || ok=0
	else
		ok=0
	fi
	if [ $ok -eq 1 ]; then
		echo "pair $tag: reusing $P, PAIR_FROM matches"
		sed 's/^/  /' "$P/PAIR_FROM"
		return 0
	fi
	echo "pair $tag: missing or stale, rebuilding $P"
	pair "$tag" || { echo "FAIL pair $tag could not be built"; exit 1; }
}

new_run() { # new_run <name>: a fresh run directory
	mktemp -d "$ROOT/$1-XXXXXX" || die "mktemp failed"
}

# --- refuse -------------------------------------------------------------------

refuse() {
	local tag=$1 P R bin before_s before_d after_s after_d
	build_tag "$tag"
	build_head
	ensure_pair "$tag"
	bin="$TAGDIR/target/release"
	P=$(pair_dir "$tag")
	R=$(new_run "r-$tag")
	echo "refuse $tag: run $R"
	set_env "$R" true
	cp "$P/xdg/baude/state-$WS.json" "$P/xdg/baude/daemon-state-$WS.json" "$R/xdg/baude/" ||
		die "cannot copy the migrated files"
	[ ! -e "$R/xdg/baude/config.json" ] || die "a config.json exists in $R/xdg/baude"
	make_probe_repo "$R/repo" || die "cannot create the probe repository"
	local S="$R/xdg/baude/state-$WS.json" D="$R/xdg/baude/daemon-state-$WS.json"
	before_s=$(sha "$S")
	before_d=$(sha "$D")

	# TUI: first frame, n with the probe repository, Enter, quit.
	run_tui "$R" true "$bin/baude" "$R/repo" "$R/tui" admit --wait-first 'persistence is blocked'
	render "$R/tui" before_n before_enter before_quit

	# Daemon: startup, save-guard line before any request, POST, alive, SIGINT.
	start_daemon "$R" true "$bin/bauded" "$R/repo" "$R/daemon"
	local ready=1 code alive=0
	wait_sessions "$R/daemon.sessions.json" || ready=0
	cp "$R/daemon.err" "$R/daemon.err.before-post"
	code=$(curl_local -o "$R/post.body" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
		--data "{\"repo\":\"$R/repo\"}" "http://127.0.0.1:$DPORT/sessions")
	echo "$code" >"$R/post.code"
	kill -0 "$DPID" 2>/dev/null && alive=1
	stop_daemon
	after_s=$(sha "$S")
	after_d=$(sha "$D")

	local schema_err='persistence is blocked: unsupported state schema version 4 in '
	local f="$R/tui.before_n.screen"
	check "O1 first frame: '${schema_err}<path>/state-$WS.json' and 'no sessions yet'" \
		eval "grep -F -- '$schema_err' '$f' | grep -qF 'state-$WS.json' && grep -qF 'no sessions yet' '$f'"
	check "O2 n opened the modal '$MODAL_TITLE'" grep -qF -- "$MODAL_TITLE" "$R/tui.before_enter.screen"
	case "$tag" in
	v2.8.1)
		check "O3 n refused with 'repository admission failed: ${schema_err}<path>'" \
			eval "grep -F -- 'repository admission failed: $schema_err' '$R/tui.before_quit.screen' | grep -qF 'state-$WS.json'"
		;;
	*)
		check "O3 n refused with '$V29_REFUSAL'" grep -qF -- "$V29_REFUSAL" "$R/tui.before_quit.screen"
		;;
	esac
	check "O4 alive_before_quit=$(mark "$R/tui.marks" alive_before_quit), no timeout mark, TUI exit $(mark "$R/tui.marks" exit_status)" \
		test "$(mark "$R/tui.marks" alive_before_quit)/$(mark "$R/tui.marks" exit_status)/$(grep -c '^timeout_' "$R/tui.marks")" = "true/0/0"
	check "O5 daemon stderr before the POST: 'daemon persistence blocked: unsupported state schema version 4 in <path>/daemon-state-$WS.json' and 'save state: persistence is blocked after a state load failure'" \
		eval "grep -F 'daemon persistence blocked: unsupported state schema version 4 in ' '$R/daemon.err.before-post' | grep -qF 'daemon-state-$WS.json' && grep -qF 'save state: persistence is blocked after a state load failure' '$R/daemon.err.before-post'"
	check "O6 daemon stdout: '0 session(s) restored'" grep -qF '0 session(s) restored' "$R/daemon.out"
	check "O7 POST /sessions answered $code '$(cat "$R/post.body")'" \
		test "$code" = 503 -a "$(cat "$R/post.body")" = 'daemon persistence is blocked after a state load failure'
	check "O8 daemon ready=$ready, alive after the POST=$alive, SIGINT exit $DRC" test "$ready/$alive/$DRC" = "1/1/0"
	check "O9 sha256 unchanged: state-$WS.json $before_s, daemon-state-$WS.json $before_d" \
		test "$before_s/$before_d" = "$after_s/$after_d"

	echo "--- observed, run root shown as <run>"
	{
		echo "tui marks: $(tr '\n' ' ' <"$R/tui.marks")"
		echo "first frame:"
		grep -F -e 'persistence is blocked' -e 'no sessions yet' "$R/tui.before_n.screen" | sed 's/^ *//; s/  */ /g'
		echo "after n:"
		grep -F -- "$MODAL_TITLE" "$R/tui.before_enter.screen" | sed 's/^ *//; s/  */ /g'
		echo "after Enter:"
		grep -F -e 'repository admission failed' -e 'State is not safely saved' "$R/tui.before_quit.screen" | sed 's/^ *//; s/  */ /g'
		echo "daemon stdout: $(cat "$R/daemon.out")"
		echo "daemon stderr before the POST:"
		cat "$R/daemon.err.before-post"
		echo "POST /sessions: $code $(cat "$R/post.body")"
	} | sed "s#$R#<run>#g"

	if [ "$FAILS" -eq 0 ]; then
		echo "C5 refuse $tag: PASS"
		return 0
	fi
	echo "C5 refuse $tag: FAIL, $FAILS observation(s) failed"
	return 1
}

# --- main ---------------------------------------------------------------------

cmd=${1:-}
case "$cmd" in
build)
	[ $# -eq 2 ] || die "usage: c5.sh build <tag>"
	build_tag "$2"
	;;
head)
	[ $# -eq 1 ] || die "usage: c5.sh head"
	build_head
	echo "$HEADDIR"
	;;
pair-v2)
	[ $# -eq 2 ] || die "usage: c5.sh pair-v2 <tag>"
	pair_v2 "$2"
	[ "$FAILS" -eq 0 ]
	;;
pair-v3)
	[ $# -eq 2 ] || die "usage: c5.sh pair-v3 <tag>"
	pair_v3 "$2"
	[ "$FAILS" -eq 0 ]
	;;
pair)
	[ $# -eq 2 ] || die "usage: c5.sh pair <tag>"
	pair "$2"
	;;
refuse)
	[ $# -eq 2 ] || die "usage: c5.sh refuse <tag>"
	refuse "$2"
	;;
*)
	die "usage: c5.sh build <tag> | head | pair <tag> | pair-v2 <tag> | pair-v3 <tag> | refuse <tag>"
	;;
esac
