#!/usr/bin/env bash
# Print the macOS crash reports of Ledgeline's programs: why each was stopped, and
# the calls every thread was in. For CI, after a failed run: a test sees only the
# signal, and what a Nix build user's program left can be read by root alone.
#
#   scripts/print-crash-reports.sh [FOLDER…]
#
# Without folders, the system's and the user's own.
set -euo pipefail

if [ $# -eq 0 ]; then
  set -- /Library/Logs/DiagnosticReports "$HOME/Library/Logs/DiagnosticReports"
fi

# As root in CI only, where sudo asks for nothing.
as_root() { if [ -n "${CI:-}" ]; then sudo -n "$@"; else "$@"; fi; }

found=0
while IFS= read -r report; do
  [ -n "$report" ] || continue
  found=1
  echo "== $report"
  # A line about the report, then the report. One that isn't as expected is
  # printed as it is.
  text=$(as_root cat "$report")
  tail -n +2 <<<"$text" | jq -r '
    . as $all
    | "stopped by: \(.exception // {} | tojson)",
      "ended by: \(.termination // {} | tojson)",
      "macOS: \(.osVersion.train // "?")",
      "said: \(.asi // {} | tojson)",
      (.lastExceptionBacktrace // [] | if length > 0 then "exception thrown at:" else empty end),
      ((.lastExceptionBacktrace // [])[]
        | "    \($all.usedImages[.imageIndex].name // "?")  \(.symbol // "?") + \(.symbolLocation // .imageOffset)"),
      (.threads | to_entries[]
        | "thread \(.key)\(if .value.triggered then " (stopped)" else "" end) \(.value.name // "") \(.value.queue // "")",
          (.value.frames[]
            | "    \($all.usedImages[.imageIndex].name // "?")  \(.symbol // "?") + \(.symbolLocation // .imageOffset)"))
  ' || echo "$text"
done < <(as_root find "$@" -maxdepth 1 -type f -name 'ledgeline*.ips' 2>/dev/null | sort | tail -n 6)

[ "$found" -eq 1 ] || echo "No crash report of Ledgeline's programs."
