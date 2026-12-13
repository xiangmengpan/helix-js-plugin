#!/usr/bin/env bash
# Test lldb-dap + DAP runInTerminal before involving hx/dapui.
# Usage: /tmp/opencode/test-dap-terminal.sh
# Env:
#   LLDB_DAP=/path/to/lldb-dap
#   LLVM_LIB=/path/to/libdir   (default: search from lldb-dap)
set -euo pipefail

RED=$'\033[31m'; GREEN=$'\033[32m'; YELLOW=$'\033[33m'; NC=$'\033[0m'
say() { printf '%s\n' "$*"; }
ok() { printf '%s✓%s %s\n' "$GREEN" "$NC" "$*"; }
warn() { printf '%s!%s %s\n' "$YELLOW" "$NC" "$*"; }
die() { printf '%s✗%s %s\n' "$RED" "$NC" "$*" >&2; exit 1; }

LLDB_DAP=${LLDB_DAP:-$(command -v lldb-dap || true)}
[ -n "$LLDB_DAP" ] || die "lldb-dap not found in PATH; set LLDB_DAP=/path/to/lldb-dap"
[ -x "$LLDB_DAP" ] || die "not executable: $LLDB_DAP"
say "lldb-dap: $LLDB_DAP"

# Locate the runtime libs used by this lldb-dap. Debian/Ubuntu LLVM packages
# put liblldb/libLLVM under usr/lib/<triplet>, not next to bin/.
find_libdir() {
  local root
  # `~/.local/bin/lldb-dap` may be a wrapper script; follow its ROOT= line.
  if head -c 64 "$LLDB_DAP" 2>/dev/null | grep -q '^#!'; then
    root=$(sed -n 's/^ROOT="\(.*\)"/\1/p' "$LLDB_DAP" | head -1)
    root=${root//\$HOME/$HOME}
  fi
  [ -n "${root:-}" ] || root=$(cd "$(dirname "$LLDB_DAP")/../../.." 2>/dev/null && pwd || true)
  for d in \
    "${LLVM_LIB:-}" \
    "$root/lib/x86_64-linux-gnu" \
    "$root/lib/aarch64-linux-gnu" \
    "$root/lib" \
    "$(dirname "$LLDB_DAP")/../lib"; do
    [ -n "$d" ] || continue
    if [ -e "$d/liblldb.so.1" ] || [ -e "$d/liblldb-20.so.1" ]; then
      echo "$d"; return 0
    fi
  done
  return 1
}

LIBDIR=$(find_libdir || true)
if [ -n "$LIBDIR" ]; then
  export LD_LIBRARY_PATH="$LIBDIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  say "LD_LIBRARY_PATH=$LIBDIR"
else
  warn "could not locate liblldb; using current environment"
fi

CHECK_BIN=$LLDB_DAP
if head -c 2 "$LLDB_DAP" 2>/dev/null | grep -q '#!'; then
  ROOT=$(sed -n 's/^ROOT="\(.*\)"/\1/p' "$LLDB_DAP" | head -1)
  ROOT=${ROOT//\$HOME/$HOME}
  TARGET=$(sed -n 's/^exec "\(.*\)" "\$@"/\1/p' "$LLDB_DAP" | head -1)
  TARGET=${TARGET//\$ROOT/$ROOT}
  [ -n "$TARGET" ] && CHECK_BIN=$TARGET
fi
if ldd "$CHECK_BIN" 2>/dev/null | grep -q 'not found'; then
  ldd "$CHECK_BIN" | grep 'not found' || true
  die "lldb-dap still has missing shared libraries; fix the LLVM installation or set LLVM_LIB"
fi
ok "lldb-dap shared libraries resolve"

TMP=$(mktemp -d /tmp/opencode/dap-term-test.XXXXXX)
trap 'rm -rf "$TMP"' EXIT
cat > "$TMP/input.c" <<'EOF'
#include <stdio.h>
int main(void) {
    char buf[64];
    printf("PROMPT: ");
    fflush(stdout);
    if (fgets(buf, sizeof buf, stdin)) printf("GOT:%s", buf);
    return 0;
}
EOF
cc -g -o "$TMP/input" "$TMP/input.c"

say
say "Launching a tiny program through lldb-dap with runInTerminal=true..."
say "This checks: adapter loads, reverse runInTerminal arrives, and argv is the program."
say

LLDB_DAP="$LLDB_DAP" PROGRAM="$TMP/input" CWD="$TMP" python3 - <<'PY'
import json, os, subprocess, sys, threading, time

lldb = os.environ["LLDB_DAP"]
program = os.environ["PROGRAM"]
cwd = os.environ["CWD"]

proc = subprocess.Popen(
    [lldb],
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    cwd=cwd,
)
seq = 0
lock = threading.Lock()
seen_reverse = []

def send(msg):
    global seq
    with lock:
        seq += 1
        msg = dict(msg)
        msg["seq"] = seq
        data = json.dumps(msg).encode()
        proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
        proc.stdin.flush()
        return seq

def read_msg(timeout=10):
    deadline = time.time() + timeout
    headers = {}
    while time.time() < deadline:
        line = proc.stdout.readline()
        if not line:
            return None
        line = line.rstrip(b"\r\n")
        if not line:
            break
        k, _, v = line.partition(b":")
        headers[k.decode().lower()] = v.strip().decode()
    n = int(headers.get("content-length", "0"))
    if n <= 0:
        return None
    return json.loads(proc.stdout.read(n))

def reader():
    while True:
        try:
            msg = read_msg(30)
        except Exception as e:
            print("reader error:", e)
            return
        if msg is None:
            return
        t = msg.get("type")
        if t == "request" and msg.get("command") == "runInTerminal":
            args = msg.get("arguments") or {}
            seen_reverse.append(args)
            print("reverse runInTerminal:")
            print(json.dumps(args, indent=2))
            send({
                "type": "response",
                "request_seq": msg["seq"],
                "command": "runInTerminal",
                "success": True,
                "body": {"processId": 0},
            })
        elif t == "event":
            ev = msg.get("event")
            if ev in ("initialized", "process", "output", "exited", "terminated"):
                print("event:", ev, json.dumps(msg.get("body")))
        elif t == "response":
            cmd = msg.get("command")
            print("response:", cmd, "success=", msg.get("success"))
            if cmd == "initialize":
                # lldb-dap sends initialized after initialize; launch now.
                send({
                    "type": "request",
                    "command": "launch",
                    "arguments": {
                        "program": program,
                        "cwd": cwd,
                        "runInTerminal": True,
                        "stopOnEntry": True,
                    },
                })
            elif cmd == "launch":
                send({"type": "request", "command": "configurationDone", "arguments": {}})
                # give adapter a moment, then stop
                time.sleep(1.0)
                send({"type": "request", "command": "disconnect", "arguments": {"terminateDebuggee": True}})

th = threading.Thread(target=reader, daemon=True)
th.start()
send({
    "type": "request",
    "command": "initialize",
    "arguments": {
        "adapterID": "lldb-dap",
        "clientID": "hx-test",
        "clientName": "hx-test",
        "linesStartAt1": True,
        "columnsStartAt1": True,
        "pathFormat": "path",
        "supportsRunInTerminalRequest": True,
    },
})
time.sleep(4.0)
proc.terminate()
try:
    proc.wait(timeout=2)
except Exception:
    proc.kill()
err = proc.stderr.read().decode(errors="replace").strip()
if err:
    print("--- lldb-dap stderr ---")
    print(err)

if not seen_reverse:
    print("RESULT: NO runInTerminal reverse request", file=sys.stderr)
    sys.exit(2)
args = seen_reverse[0].get("args") or []
print("RESULT: argv =", args)
if not args:
    print("RESULT: runInTerminal args empty", file=sys.stderr)
    sys.exit(3)
if os.path.basename(args[0]).startswith("lldb-dap"):
    print()
    print("INFO: lldb-dap <=20 launches another lldb-dap helper via runInTerminal.")
    print("      hx must rewrite argv[0] to the configured adapter command/wrapper,")
    print("      or the child needs LD_LIBRARY_PATH (otherwise liblldb-20.so.1 is missing).")
    print("RESULT: OK (adapter sent runInTerminal)")
    sys.exit(0)
print("RESULT: OK (runInTerminal directly launches the debuggee)")
PY

say
ok "lldb-dap/runInTerminal check passed"
say
say "If hx still shows a home shell, its launch config is not using the terminal:"
say "  - use the 'binary (terminal)' language template, or"
say "  - lldb-dap <=20: add runInTerminal=\"true\" under [config.args] in .helix/launch.toml"
say "  - lldb-dap >=21: add console=\"integratedTerminal\" under [config.args]"
