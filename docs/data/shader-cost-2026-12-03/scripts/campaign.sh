#!/bin/bash
# campaign.sh <selected.tsv> <raw dir> <pso dir> [EXTRA_VAR=value ...]
# One process per pipeline: `warm --these 0,<index>` (0 is a primer: the host's own
# start-up pipelines are made in its window, not in the target's).
set -u
I=/tmp/opencode/isa
sel=$1; raw=$2; psos=$3; shift 3
W=${ISA_WORK:-$I/work}
PRIMER_KEY=1efe370fadb20278c992cd208efc330b
mkdir -p "$raw" "$psos"
tail -n +2 "$sel" | while IFS=$'\t' read -r n key rest; do
  [ -s "$raw/${n}_$key.log" ] && grep -q "^made $n " "$raw/${n}_$key.log" && continue
  # nothing of an earlier pipeline may be loaded: only the primer's file stays
  find "$W/cache/pipelines" -name '*.pso' ! -name "$PRIMER_KEY.pso" -delete
  "$I/scripts/one.sh" "0,$n" "$raw/${n}_$key.log" "$@"
  code=$?
  if [ $code = 90 ]; then echo "game running; stopping at $n"; exit 90; fi
  f=$(find "$W/cache/pipelines" -name "$key.pso" | head -1)
  [ -n "$f" ] && mv "$f" "$psos/$key.pso"
  echo "$n $key exit=$code $(grep -c 'SHADER STATS' "$raw/${n}_$key.log") blocks"
done
echo "campaign done"
