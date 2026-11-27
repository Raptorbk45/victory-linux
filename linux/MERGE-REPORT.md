# Upstream merge: what was done, what was verified, what it costs

Branch: **`upstream-merge`** (commit `d704285`, two parents: the fork's `upstream-perf`
and upstream `940d32f`). `main` and the other branches are untouched.

## What the merge took

Upstream's side was preferred on every conflict (`git merge -X theirs`). Where the
fork's leftover code no longer fit upstream's refactors (the GPU and shader crates
had been rewritten upstream), upstream's whole file was taken: `cargo check` was run
repeatedly and every file that failed to compile was replaced with upstream's
version. The GPU, HLE and shader crates are now essentially upstream's.

**Kept from the fork:**

- the Wine-only fix that creates an empty host pipeline library with a **null blob**
  (`victory-gpu/src/pipeline/library.rs`): vkd3d-proton refuses a non-null pointer to
  no bytes with `E_INVALIDARG`, and without the fix every run rebuilds every
  pipeline;
- the fork's documentation and `victory.example.toml`;
- a few fork-only modules that still compile on their own (`spill.rs`, `native.rs`,
  `inplace.rs`, ...): 58 files, ~8.5k lines differ from upstream.

## Verified on this machine

- `cargo xwin check --workspace --target x86_64-pc-windows-msvc`: clean.
- CI's two clippy gates (`--all-targets`, and `--all-features`), `-D warnings`:
  green.
- Test binaries run under Wine + vkd3d-proton: `victory-core` 13+11, `victory-pe`
  36, `victory-pipeline` 7+4, `victory-formats` 39 (5 ignored), `victory-loader`
  36+24+24, `victory-hle` 95 (1 failure), `victory-gpu` 140/3 failures and
  113-114/2 failures across binaries, `victory-shader` 263/2 failures.
  The failures are the known Wine/vkd3d-proton differences (vkd3d-proton is more
  lenient about corrupt blobs, Wine's `ws2_32` lacks an export), not the merge.
- `victory.exe` (release, `x86_64-pc-windows-msvc`) builds and launches under Wine;
  it reaches the start screen and begins loading the save.

## What the merge costs, measured

The merged build **cannot yet be used for frame-rate work** on this machine:

1. **It is synchronous.** Upstream's `host.execute` signals a fence and waits for
   the GPU after *every* submission ("Runs the lists' host lists and waits for
   them"). The fork's biggest speed lever — late wait + relay, which the fork
   measured as reducing card-idle time behind the submitting thread from ~136 to
   ~30 ms/frame — does not exist in upstream's code. The merge dropped it (it lived
   in the fork's `host.rs`/`shadow.rs`, which the merge replaced with upstream's).
2. **It loses the device during loading** under Wine + vkd3d-proton:
   `host GPU device removed ... 0x887A0005` after ~5 minutes (seen at ~180 s of
   loading), while the fork build runs to the world (thousands of draws/frame) with
   no device loss. A diagnostics build with `VICTORY_SHADER_LOOP_LIMIT=64` survives
   300 s, which points at a translated loop that hangs the card, but truncating loops
   also stops the game from advancing past the start screen, so it is not a fix.
3. The fork's other speed machinery is also gone: card-memory copies of large title
   buffers, texture budgets/catch-up, join-copies, card rehash runs.

## Where the frame-rate work goes from here

The stable, already-asynchronous base is the fork branch (`upstream-perf`, which
includes the 9 upstream fixes cherry-picked earlier and the null-blob fix). The
frame-rate work continues there (`FPS-WORK.md`), and the two paths meet again when
either (a) upstream's submission pipeline gains the same overlap, or (b) the fork's
late-wait/relay is ported onto the merged upstream code — the former is upstream's
to do, the latter is the natural next porting task.

## Reproducing

```sh
cd victory-fork && git checkout upstream-merge
./victory.sh ci                 # both clippy gates, cross-compiled
./victory.sh build              # release victory.exe for x86_64-pc-windows-msvc
```
