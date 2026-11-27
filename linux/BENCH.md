# Benchmarking without fooling ourselves

Two things make two runs of this title look different for reasons that have nothing
to do with the change being tested:

1. **The save.** The title autosaves a checkpoint. A new run continues from it, so
   it starts at a different scene than the run before. `bench.sh` deletes
   `data/<title>/saves` before every run (settings are kept), so every run starts
   from the same place.
2. **The caches get warmer every run.** Translated shaders (`cache/shaders`),
   compiled host pipelines (`cache/pipelines/host-pipelines.bin`) and
   vkd3d-proton's own cache all grow as the title asks for more. A run after a
   slow run is faster because of what the slow one taught the cache, not because
   of a switch. `bench.sh` restores the caches from `caches/` before every
   measured run, so every run starts from the same cache state.

## Using it

Take the baseline caches once, after a run that has reached the cutscene (otherwise
the baseline holds only the menus' pipelines):

```sh
SNAPSHOT=1 ./bench.sh snapshot
```

Then two runs per configuration — one configuration per label, switch in the
environment:

```sh
./bench.sh baseline 2
VICTORY_CARD_REHASH_RUNS=1 ./bench.sh rehash 2
VICTORY_JOIN_COPIES=1 ./bench.sh join 2
```

Each run writes `runs/<label>-<i>.log` and the script prints, per log, the median of
the frame lines for the menus (draws/frame ≤ 99) and for the cutscene (≥ 200):
frame time, the texture term, and dropped draws.

Options:

- `WARM=1` leaves the caches as they are (no restore) — for measuring the warm-up
  path itself.
- `TIMEOUT=<s>` changes the per-run wall clock (default 600).
- `VICTORY_LOG` defaults to `victory_gpu=info`; the frame line needs that level.

## What it cannot control

- **The clicking.** The menus are interactive; drive them the same way each run.
  If it becomes a problem, a diagnostics build can press keys on a schedule
  (`VICTORY_KEYS=30:Enter,35:X`), which would make the whole timeline fixed.
- **Pipelines the snapshot does not have.** A run that reaches new content compiles
  new pipelines; the next run starts from the snapshot again, so it pays that cost
  again. That is deliberate (equal conditions), but it means the reported times are
  "cold for anything past the snapshot".
- **The scene.** The title is not deterministic frame by frame; the cutscene has
  different shots. The median over the cutscene window smooths some of it, not all.
  Two runs per configuration is the minimum; more is better.
