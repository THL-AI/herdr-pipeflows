#!/bin/bash
# The exam of an engine: ENGINE="<command>" exam/run.sh [test...]. Without names all tests run, a few at a time, as most of their
# time is waiting. SLOW=1 adds what takes more than a minute. The command needs whole paths. Ends with 1 when a test fails.
[ -n "$ENGINE" ] || { echo 'Which engine? ENGINE="<command>" exam/run.sh' >&2; exit 2; }
cd "$(dirname "$0")" || exit 2
if [ $# -gt 0 ]; then printf '%s\n' "$@"; else sed -n 's/^    def \(test_[a-z_]*\).*/\1/p' test_outside.py; fi |
  xargs -P "${JOBS:-12}" -I{} sh -c 'o=$(python3 -W ignore -m unittest -q "test_outside.Test.$1" 2>&1) && { case $o in *skipped=*) echo "skip  $1";; *) echo "ok    $1";; esac; exit; }; printf "FAIL  %s\n%s\n" "$1" "$o"; exit 1' - {}
[ $? = 0 ]
