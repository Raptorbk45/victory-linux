# Where the extra instructions come from, 3 December 2026

`docs/shader-cost-2026-12-03.md` measured that the code that runs on the
card has 3 to 4 times the console's instructions. This reads the final
listings of six of those shaders (two of the main geometry's mesh shaders,
one of the shadows', one of the characters' compute, a pixel shader of the
main geometry and a ray tracing resolve) instruction by instruction, puts
them beside the console's code, and says what in `victory-shader` makes the
difference. The full analysis, in Spanish, with the listings annotated, is
in `data/shader-why-2026-12-03/README.es.md`.

## What the final code is made of

Share of the final code, averaged over the six shaders:

| What | Share |
|---|---:|
| The shader's own work (it has a counterpart in the console's code) | ~26 % |
| Finding each view of memory on the card | ~25 % (38 % in the shadows' shader) |
| `s_delay_alu`, a wait this generation of cards needs | ~13 % |
| The bounds check of each access | ~8 % |
| Copies, control flow, waits for memory | ~17 % |
| Addresses, constants, memory | ~10 % |

The shader's own vector work is 1.06 times the console's. Nearly all the
growth is elsewhere.

## The causes

1. **Finding each view on the card.** Where the console loads a buffer's
   descriptor with one `s_load_dwordx4`, the final code makes some 30 to 45
   scalar instructions: read the view's record, decode its kind, read the
   table's row, build the 40-bit address, pick one of 64 blocks of 2 GiB,
   load that block's descriptor from the heap (`record_range` and
   `address_view` in `emit/lower.rs`). Views at a fixed place are worked
   out in the entry block, so their registers live through the whole
   program.
2. **The bounds check of each access** (`at()` in `emit/lower.rs`): an add,
   a compare against the length and a select to -16, on every access. Scalar
   loads of a view are split into dwords with a check each: one
   `s_buffer_load_dwordx16` of the console comes out as 16 checked loads.
3. **`v_readlane` and `v_writelane` are all spills of scalar registers** by
   the driver's compiler: `v_writelane` equals RADV's "Spilled SGPRs" in 193
   of 193 shaders. About 31 % of what is spilled comes from the view machinery
   of causes 1 and 2. Not lane operations of the title or of the translator.
4. **`s_delay_alu` and copies** grow with the rest: the view machinery is
   chains of scalar instructions each waiting on the one before.
5. **Wave size explains nothing.** The host runs every shader at the
   console's wave size.

## The odd shader

`CS_ScreenProbes_ActivateProbes` (`b538852f58c99307`) is real code of some
85,000 instructions: a neighbour search unrolled into 3,281 leaves. The
translator's dead code pass removes 88 % of its loads. Either it knows
something the console's compiler did not, or the translation loses a
dependency (a write under a mask taken as covering every lane) and the
probes come out wrong. Not determined; to be checked against
`VICTORY_SHADER_OPT=0`.

## The changes, by estimated saving

Estimates on the measured listings, in final instructions.

| Change | Saving, all 72 | Difficulty | Risk |
|---|---:|---|---|
| The host resolves each view when it writes the record (the slot of a view of the exact range), the card loads that descriptor and the hardware checks the bounds, as on the console | ~21 % (25 to 46 % in the six) | High: translator and host | Medium: records must follow the table |
| One bounds check per console instruction on scalar loads | ~5 % | Low to medium | Low |
| Views at a fixed place not worked out in the entry block | up to ~4 % | Medium | Low |
| Vector loads of 4 dwords kept whole | ~2 % | Medium | Medium |
| `WIDE` (`VICTORY_SHADER_OPT=127`), there already | ~1.5 % | None | Low |
| Upstream pull request 257 | 0.5 % | Trivial | Low |
| Upstream pull request 166, `VICTORY_SHADER_OPT=191` | ~0 | — | — |

The first is the only one that moves the 3.8 times visibly (to some 2.3 to
2.6 in mesh and pixel shaders, with the next two), and the only one that
takes out a chain of dependent memory reads before each access, which is
latency, the thing the card seems bound by. It is being made.
