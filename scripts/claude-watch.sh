#!/usr/bin/env sh
# Watch TODO.md's "Active Queue for Claude (Assigned by Antigravity)" and run Claude Code
# on each unchecked `- [ ] **[Q-XX]**` ticket.
#
# Usage:
#   ./scripts/claude-watch.sh           # continuously poll and execute queued tickets
#   ./scripts/claude-watch.sh --once    # execute at most one queued ticket and exit
#   ./scripts/claude-watch.sh --status  # print open queued tickets and exit
set -eu

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
TODO_FILE="$ROOT_DIR/TODO.md"
CLAUDE_BIN="${CLAUDE_BIN:-$(command -v claude 2>/dev/null || echo "$HOME/.local/bin/claude")}"
CLAUDE_FLAGS="${CLAUDE_FLAGS---dangerously-skip-permissions}"
POLL_INTERVAL="${POLL_INTERVAL:-15}"
LOCK_FILE="/tmp/moolux-claude-watch.lock"

usage() {
    echo "usage: $0 [--once | --status]" >&2
    exit 1
}

list_tickets() {
    awk '
        /^## Active Queue for Claude/ { in_queue = 1; next }
        in_queue && (/^---$/ || /^## /) { exit }
        in_queue && /^- \[ \] \*\*\[Q-[0-9]+\]/ { print }
    ' "$TODO_FILE"
}

next_ticket() {
    list_tickets | awk 'NR == 1 { print; exit }'
}

run_ticket() {
    ticket="$1"
    [ -x "$CLAUDE_BIN" ] || {
        echo "[claude-watch] claude binary not found or not executable: $CLAUDE_BIN" >&2
        return 1
    }
    echo "[claude-watch] Running: $ticket"
    prompt="Follow CLAUDE.md and TODO.md's 'Active Queue for Claude (Assigned by Antigravity)'. Execute this ticket:
$ticket

Read its full details in TODO.md, implement all changes cleanly in MooLux (preserving pure-Rust static x86_64-unknown-linux-musl invariants), run the ticket's verification commands (and relevant tests), mark the ticket '- [x]' in TODO.md, commit cleanly on main (or merge to main), and git push origin main."

    (
        flock -n 9 || {
            echo "[claude-watch] another claude-watch run holds $LOCK_FILE" >&2
            return 2
        }
        cd "$ROOT_DIR"
        # shellcheck disable=SC2086
        "$CLAUDE_BIN" -p $CLAUDE_FLAGS "$prompt"
    ) 9>"$LOCK_FILE"
}

MODE="loop"
case "${1:-}" in
    "") ;;
    --once) MODE="once" ;;
    --status) MODE="status" ;;
    *) usage ;;
esac

if [ "$MODE" = "status" ]; then
    open="$(list_tickets)"
    if [ -z "$open" ]; then
        echo "[claude-watch] Queue is empty"
    else
        printf '%s\n' "$open"
    fi
    exit 0
fi

if [ "$MODE" = "once" ]; then
    git -C "$ROOT_DIR" pull --rebase --autostash -q || true
    ticket="$(next_ticket)"
    if [ -z "$ticket" ]; then
        echo "[claude-watch] Queue is empty"
        exit 0
    fi
    run_ticket "$ticket"
    exit $?
fi

echo "[claude-watch] Watching $TODO_FILE (poll=${POLL_INTERVAL}s)..."
while true; do
    git -C "$ROOT_DIR" pull --rebase --autostash -q || true
    ticket="$(next_ticket)"
    if [ -n "$ticket" ]; then
        if ! run_ticket "$ticket"; then
            echo "[claude-watch] Ticket execution returned non-zero; retrying after ${POLL_INTERVAL}s" >&2
        fi
    fi
    sleep "$POLL_INTERVAL"
done
