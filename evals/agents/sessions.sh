#!/bin/bash
# sessions.sh ROUND COMMAND [ARGS...] runs COMMAND for each session of a round that has not finished,
# with the prompt on its input. It stops at the first that fails; run it again to go on from there.
set -u
round=$(realpath "$1") && shift || exit 2
rounds=$(dirname "$round")
repository=$(realpath "$(dirname "$0")/../..")
case "$HOME/" in "$rounds"/*) echo "$rounds is hidden from the sessions, so it cannot hold the home directory" >&2; exit 2 ;; esac
while read -r session <&3; do
  posed=$round/posed/$session
  [ "$(cat "$posed/exit" 2>/dev/null)" = 0 ] && continue
  rm -rf "${round:?}/${session:?}" "$posed/turns" "$posed/exit"
  mkdir -p "$round/${session%/*}" "$posed/turns"
  cp -a "$posed/start" "$round/$session"
  bwrap --die-with-parent --unshare-pid --dev-bind / / --proc /proc --tmpfs /tmp \
    --bind "$round/$session" /tmp/session/work --bind "$posed/turns" /tmp/session/turns \
    --ro-bind "$round/posed/bin/${session%/*}" /tmp/session/bin \
    --tmpfs "$rounds" --tmpfs "$repository" \
    --setenv PATH "/tmp/session/bin:$PATH" --chdir /tmp/session/work \
    "$@" < "$posed/prompt.txt" > "$posed/transcript.jsonl" 2> "$posed/errors.txt"
  code=$?
  echo "$code" > "$posed/exit"
  echo "$session: exit $code"
  [ "$code" = 0 ] || { echo "stopped: see $posed/errors.txt and the end of transcript.jsonl" >&2; exit 1; }
done 3< "$round/posed/sessions.txt"
