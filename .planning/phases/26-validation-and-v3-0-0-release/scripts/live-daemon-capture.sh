#!/usr/bin/env bash
# Phase 26 plan 26-07: the one daemon launch both the rehearsal and the owner's
# live run use for a daemon-state-<ws>.json file.
#
# usage: bash live-daemon-capture.sh <bauded> <out dir> <label>
#
# Starts <bauded> on a free 127.0.0.1 port, never 8642 or 8643, with stdout to
# <out>/<label>.out and stderr to <out>/<label>.err; waits at most 60 s for the
# `bauded listening on ` line, which bauded prints only after restore, and so
# after the `state migration: ` line; saves GET /rows to <out>/<label>.rows.json;
# then sends SIGINT and requires exit 0. A served GET /rows proves the server
# is serving, so the SIGINT reaches its graceful shutdown handler.
#
# It sets no environment variable and prints no environment value and no file
# content: the caller's environment decides the state root and the workspace.
# The three files are mode 0600. Prints `capture: PASS <label>` only when every
# step passed, else one `FAIL <step>` line and exits 1.
set -u
umask 077

fail() {
	echo "FAIL $1"
	exit 1
}

[ $# -eq 3 ] || { echo "usage: live-daemon-capture.sh <bauded> <out dir> <label>" >&2; exit 2; }
BIN=$1
OUT=$2
LABEL=$3
case "$LABEL" in "" | */* | .*) fail "label" ;; esac
[ -x "$BIN" ] || fail "binary"

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P) || fail "script-dir"
REPO=$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel 2>/dev/null || true)
[ -n "$REPO" ] && REPO=$(cd "$REPO" && pwd -P)

mkdir -p "$OUT" || fail "out-dir"
OUT=$(cd "$OUT" && pwd -P) || fail "out-dir"
if [ -n "$REPO" ]; then
	case "$OUT/" in "$REPO"/*) fail "out-dir-inside-repository" ;; esac
fi
for f in "$OUT/$LABEL.out" "$OUT/$LABEL.err" "$OUT/$LABEL.rows.json"; do
	[ -e "$f" ] || [ -L "$f" ] && fail "out-exists"
done

PORT=""
for _ in 1 2 3 4 5 6 7 8 9 10; do
	PORT=$(/usr/bin/python3 -I -c 'import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])') || fail "port"
	case "$PORT" in 8642 | 8643) PORT="" ;; *) break ;; esac
done
[ -n "$PORT" ] || fail "port"

"$BIN" --bind "127.0.0.1:$PORT" >"$OUT/$LABEL.out" 2>"$OUT/$LABEL.err" &
PID=$!

stop_hard() {
	kill -KILL "$PID" 2>/dev/null
	wait "$PID" 2>/dev/null
	chmod 600 "$OUT/$LABEL.out" "$OUT/$LABEL.err" 2>/dev/null
}

ready=0
for _ in $(seq 1 60); do
	if grep -q '^bauded listening on ' "$OUT/$LABEL.out" 2>/dev/null; then
		ready=1
		break
	fi
	kill -0 "$PID" 2>/dev/null || break
	sleep 1
done
if [ $ready -ne 1 ]; then
	stop_hard
	fail "listening"
fi

/usr/bin/curl --noproxy '*' -sf --max-time 10 -o "$OUT/$LABEL.rows.json" "http://127.0.0.1:$PORT/rows"
rc=$?
if [ $rc -ne 0 ]; then
	stop_hard
	fail "rows"
fi

kill -INT "$PID" 2>/dev/null
exited=0
for _ in $(seq 1 30); do
	if ! kill -0 "$PID" 2>/dev/null; then
		exited=1
		break
	fi
	sleep 1
done
if [ $exited -ne 1 ]; then
	stop_hard
	fail "exit"
fi
wait "$PID"
drc=$?
chmod 600 "$OUT/$LABEL.out" "$OUT/$LABEL.err" "$OUT/$LABEL.rows.json" || fail "mode"
[ $drc -eq 0 ] || fail "exit"
echo "capture: PASS $LABEL"
