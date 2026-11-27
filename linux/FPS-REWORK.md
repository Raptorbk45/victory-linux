# Rework: overlap the submit tail with the title's frame

Target: the frame is ~300 ms while the title's own logic is ~179 ms. The gap is
the layer's tail that does not overlap the title. This is the plan to close it.

## Stage 1 done (measured, commit `4fc6dae`)

- The present settles in **~0 ms** (`TAIL_SETTLE_US`): `VICTORY_LATE_WAIT` + the
  relay already settle everything before the present. Nothing to gain there.
- The tail after the title's last `ExecuteCommandLists` is **~0 ms**
  (`TAIL_PREP_US`): the title submits and the present follows at once.
- The real bottleneck is the **submitting thread's "preparing" (103 ms)**,
  against a GPU of only ~37 ms (card 11 % busy): the card idles ~59 ms/frame
  waiting for it.
- Inside "preparing": copies 41 ms + textures 1 ms + **~61 ms that is not
  labelled** — and it is *not* the descriptor heap sync, which already runs on
  its own thread (`VICTORY_HEAP_SYNC_ASIDE=1`) and is parallel across pages. It
  is the list assembly / submission finalization still on the submitting thread.

So the next step narrows to: instrument `host.execute`'s preparation and split
those ~61 ms, then parallelize the part that can be.

## What was measured (ava fork, RX 7700 XT, Ryzen 5 5600X, Wine)

Per frame (`runs/ava.log`, `manual.log`):

- card idle **246.8 ms** of a ~300 ms frame:
  - **179 ms** "the title had not submitted" — the game's own logic, irreducible;
  - **67.6 ms** "the submitting thread was working" — our tail, exposed;
  - the rest, our card steps/copy-back already hidden.
- submitting thread "preparing" ≈ 103 ms: copies 60 ms (76.9 MB, `rep movsb`,
  verified not the fault fallback — the fallback is 1–3 %), descriptor sync
  ~43 ms.
- copy-back (relay thread) ≈ 45 ms (43 MB), already overlapped.

So the frame ≈ title 179 + submit tail 68 + GPU 53 + present/copy-back 45, with
about 45 ms of overlap. The tail is the one thing left to hide.

## Why the tail is exposed (current model)

`VICTORY_ASYNC_SUBMIT` + `VICTORY_LATE_WAIT` already send submissions ahead: 29
submissions/frame, ~17.4 "in the line". The exposed 68 ms is what the submit
thread still does *after* the title has submitted everything for the frame —
the last submission's preparation (its copies + descriptor sync) plus the
present, which nothing can overlap because the title is done producing work.

## The change, in stages (small, reversible, measured each time)

1. **Instrument the tail**: time, per frame, the submit thread's work *after*
   the title's last submission of the frame (which submissions it is, how many
   bytes/lists). Confirms the 68 ms is the last submissions, not a serial
   bottleneck mid-frame.
2. **Drain earlier**: today the submit thread prepares submissions in arrival
   order. Try preparing the *last* submission's descriptor sync and copies
   speculatively as soon as its lists are recorded (they already are, earlier in
   the frame), so by the time the title submits it, only the finalize remains.
3. **Present without waiting for the tail**: move the copy-back of the last
   submission after the present (the title reads those bytes next frame, not
   this one) — the relay already lands on its own thread; the point is to not
   let the present wait for the last submission's back.
4. **Measure**: each stage against the 246.8/179/67.6 split. Stop when the
   frame reaches ~230–240 ms (the realistic floor with the GPU and copy-back
   still partially serial).

## Risk and how it is contained

Changing the settle/present order can hand the title memory that a shader has
not finished writing (visual corruption) or a fence before its flight landed.
Every stage is a separate commit, reverted if the frame does not move or the
picture regresses. The existing switches (`VICTORY_LATE_WAIT*`,
`VICTORY_RELAY`, `VICTORY_ASYNC_SUBMIT`) stay as the fallback.

## State

Branches: `ava-latest` (the fork + Wine fixes + `VICTORY_SKIP_CS_KB` +
copy-fallback diagnostics). Build: `.toolchain/target-ava`. Baseline to beat:
**3.2–3.5 fps / ~290 ms** steady world.
