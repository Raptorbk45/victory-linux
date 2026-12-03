# What translation costs in shader code, 3 December 2026

The title's shaders come as machine code for the console's card.
`victory-shader` translates them to DXIL, vkd3d-proton takes that to SPIR-V,
and RADV compiles it to machine code for the PC's card. This is a count of
that last code against the console's original, shader by shader, for the
shaders a real frame uses most.

**The code that runs on the card has 3 to 4 times the instructions of the
console's original**: a median of 3.84 over the 73 shaders measured
(quartiles 3.22 and 4.17), and 2.89 over the 121 pixel shaders drawn with
them.

One machine: Radeon RX 7700 XT (RADV NAVI32, the patched Mesa 26.3.1 of
`setup.sh`), the vkd3d-proton of the prefix, `victory.exe` of this branch at
`2ab6005`, translator version 10, the Series S profile's settings.

## How it was measured

- The shaders: the 73 most used in one captured frame (by the events that
  name them in an RGP capture, and by events times instructions), with at
  least five of each family of the frame's cost map
  (`docs/profiling-2026-12-02.md`). `data/shader-cost-2026-12-03/targets.tsv`.
- The console's count: the instructions of the title's own code, from the
  translator's census of every container.
- The final count: `victory.exe warm --these 0,<index>`, one process a
  pipeline and none beside it, with `RADV_DEBUG=shaderstats`, in the
  environment `run.sh warm` makes, on a cache folder of its own with no
  pipeline in it, so RADV compiles. What RADV prints as `Instructions` is
  the count. 217 pipelines: every known pipeline with one of the 73 that
  some run drew. Each shader stands in the table with one of them, chosen
  before looking at its result.
- A second pass with the listing (`RADV_DEBUG=shaderstats,asm,...`) counts
  each instruction by name.
- Checked: RADV prints nothing for a pipeline it has in cache, and printed
  for all 217; one block a stage and no variant in any of them; the machine
  code of each shader is byte for byte inside the game's own cached pipeline
  in 370 of 370 blocks, so this is the code the game runs.

The whole method, with the commands, is in
`data/shader-cost-2026-12-03/README.es.md` (in Spanish) and the scripts
beside it (they carry the paths of the machine they ran on).

## By family

Sums over the family's shaders; "by use" weighs each shader by its events in
the captured frame. `s_delay_alu` is a wait the compiler puts between
instructions on this generation of cards and the console's code has none of;
it is the only thing taken off, and only in its own columns.

| Family | Shaders | Console | Final | Final / console | Without `s_delay_alu` | By use | By use, without `s_delay_alu` |
|---|---:|---:|---:|---:|---:|---:|---:|
| Main geometry, mesh shaders | 11 | 10,213 | 40,257 | 3.94 | 3.41 | 3.99 | 3.45 |
| Shadow geometry | 9 | 5,544 | 19,683 | 3.55 | 3.07 | 3.40 | 2.91 |
| Main geometry, skinned | 5 | 522 | 2,929 | 5.61 | 4.85 | 4.59 | 3.94 |
| Characters' compute | 5 | 15,933 | 34,495 | 2.17 | 1.92 | 2.24 | 1.99 |
| Hair | 5 | 9,477 | 18,162 | 1.92 | 1.66 | 2.27 | 1.95 |
| Lights (classified, tiled) | 5 | 1,741 | 4,263 | 2.45 | 2.14 | 3.96 | 3.38 |
| Indirect light, without `b538852f` | 4 | 16,953 | 57,414 | 3.39 | 2.98 | 3.37 | 2.96 |
| Ray tracing and visibility buffer | 14 | 223,947 | 903,318 | 4.03 | 3.48 | 4.00 | 3.46 |
| Post processing | 5 | 538 | 2,602 | 4.84 | 4.12 | 4.95 | 4.21 |
| Others | 9 | 8,220 | 24,993 | 3.04 | 2.66 | 3.01 | 2.64 |
| All 73 | 73 | 378,569 | 1,125,800 | 2.97 | 2.57 | 3.66 | 3.17 |
| All without `b538852f` | 72 | 293,088 | 1,108,116 | 3.78 | 3.27 | 3.79 | 3.28 |

By stage: mesh 3.72, vertex 3.85, compute 2.93 (by use 3.65, 3.56, 3.67).

`b538852f58c99307` (`CS_ScreenProbes_ActivateProbes`) has 85,481
instructions in the console's count and 10,929 out of the translator; why is
not looked into. It is left out of its family's row and shown in the totals
both ways.

The pixel shaders drawn with them, not weighed (the capture has no events
for pixel shaders):

| Drawn with | Shaders | Console | Final | Final / console | Without `s_delay_alu` |
|---|---:|---:|---:|---:|---:|
| Main geometry, mesh | 10 | 11,005 | 40,433 | 3.67 | 3.21 |
| Main geometry, skinned | 6 | 492 | 1,924 | 3.91 | 3.35 |
| Lights | 65 | 296,066 | 787,957 | 2.66 | 2.35 |
| Others | 37 | 59,545 | 215,392 | 3.62 | 3.09 |
| Shadow geometry | 2 | 79 | 689 | 8.72 | 7.25 |
| Hair | 1 | 24 | 104 | 4.33 | 3.58 |
| All | 121 | 367,211 | 1,046,499 | 2.85 | 2.50 |

## What the final code is made of

Over the 73:

- Vector instructions, the shader's own work: 258,887 in the console's code,
  498,226 in the final (30,984 of them paired), 1.9 times.
- Scalar instructions: 66,943 in the console's code, 356,134 in the final,
  5.3 times. Most of the growth is here.
- `v_readlane` and `v_writelane`, one lane of a wave read or written by
  itself: 12.9 % of the final code.
- Copies between registers: 10.3 %.
- `s_delay_alu`: 13.4 %, the most frequent instruction of all (151,306).
- `s_waitcnt*`: 3.9 %.

## What it says and what it does not

- It says the translated shaders are where the card's time can be going: the
  card runs programs three to four times as long as the title's. It fits a
  card several times a Series S giving the Series S's frame rate.
- These are instructions in the program, not instructions run: a shader with
  loops and branches runs more or fewer than its length. The ratio is not a
  ratio of time, and no figure in milliseconds follows from it.
- There is no control: a shader compiled for this card from its source, to
  tell what of the ratio is the translation and what the compiler and the
  card's generation. By what the extra instructions are (scalar arithmetic,
  single lanes, copies) most of it is taken to be the translation's. Taken,
  not shown.
- `VS_TiledLighting` (512 events) is measured with the geometry stage
  Victory adds to its rectangle lists melted into it: 675 instructions
  against 165, the added stage's among them.
- Of 25 shaders measured in more than one pipeline, 19 give the same count
  in all and 6 differ by 1.6 to 25 %.

## What it corrects

`docs/profiling-2026-12-02.md` says the hair program has 2.2 times the
console's instructions. That was the count out of the translator, before the
driver; the final code of the hair programs is 1.8 to 2.0 times. Out of the
translator, weighed by use in the same frame, the whole frame is 3.07 times
the console's (2.10 without the instructions that run nothing); the driver
does not make it shorter.

## What comes next

Read the final listings of the main geometry's shaders, the dearest family
of the frame and one of those that grow most, and say what the extra scalar
instructions and the single-lane ones are and what in the translator makes
them. Any change there is in `victory-shader`: every shader translates again
and every pipeline is prepared again, so changes are to be gathered and made
at once, with `VICTORY_SHADER_OPT=191` and upstream pull requests 166 and
257 among them.

## Files

`data/shader-cost-2026-12-03/`:

- `results.tsv`: one row a shader measured (73 `target`, 121
  `pixel_partner`), with every figure RADV prints.
- `asm.tsv`: how many times each instruction stands in each final listing.
- `targets.tsv`, `selected.tsv`: the shaders chosen and the 217 pipelines
  made.
- `README.es.md`, `scripts/`: the method in full.

The raw logs (232 MB) are not in the repository.
