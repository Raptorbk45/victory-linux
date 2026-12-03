#!/usr/bin/env python3
"""parse.py <raw dir> <pso dir> <out.tsv>
One row per stats block RADV printed in the window of the target pipeline
(between `at N` and `made N` of the worker), with the shader it belongs to and
the check of its machine code against the file of the user's real cache."""
import csv, glob, os, re, struct, sys

X = "/home/emilianolx/victorylinux/.scratch/victory-xmem"
REAL = X + "/local/cache/pipelines/native-shadow-bounds-1+cull-write-pages-1-9e591e60a7fc6592"
I = "/tmp/opencode/isa"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
BLOCK_STAGE = [("Compute Shader", "compute"), ("Mesh Shader", "mesh"), ("Vertex Shader", "vertex"),
               ("Pixel Shader", "pixel"), ("Geometry Shader", "geometry"), ("Task Shader", "task")]
STATS = ["Code size", "Instructions", "Copies", "Branches", "VALU", "SALU", "VMEM", "SMEM", "VOPD",
         "VMEM Clause", "SMEM Clause", "Latency", "Inverse Throughput", "SGPRs", "VGPRs",
         "Spilled SGPRs", "Spilled VGPRs", "Pre-Sched SGPRs", "Pre-Sched VGPRs", "LDS size",
         "Scratch size", "Subgroups per SIMD", "Combined inputs", "Combined outputs", "Hash",
         "Driver pipeline hash"]


def window(path, n):
    """Lines between `at n` and `made n`, and what `made` said."""
    lines = [ANSI.sub("", l.rstrip("\n")) for l in open(path, errors="replace")]
    try:
        a = lines.index(f"at {n}")
    except ValueError:
        return None, None, lines
    for b in range(a + 1, len(lines)):
        if lines[b].startswith(f"made {n} "):
            return lines[a + 1:b], lines[b].split(), lines
    return lines[a + 1:], None, lines


def blocks(win):
    out = []
    i = 0
    while i < len(win):
        if win[i] == "*** SHADER STATS ***" and i > 0 and win[i - 1].endswith(":"):
            name = win[i - 1][:-1]
            d = {}
            i += 1
            while i < len(win) and not win[i].startswith("****"):
                if ": " in win[i]:
                    k, v = win[i].split(": ", 1)
                    d[k] = v
                i += 1
            out.append((name, d))
        i += 1
    return out


def find_code(blob, exec_size, hash_):
    """The machine code of the shader whose statistics name `hash_`, from a
    pipeline file made with statistics kept (radv_shader_serialize's layout)."""
    pat = struct.pack("<I", exec_size)
    o = 4
    while True:
        o = blob.find(pat, o)
        if o < 0:
            return None
        code_size, _, ir, disasm, stats, dbg = struct.unpack_from("<6I", blob, o - 4)
        if ir == 0 and disasm == 0 and stats == 112 and dbg == 0 and code_size >= exec_size \
                and struct.unpack_from("<I", blob, o + 20 + 48)[0] == hash_:
            return blob[o + 20 + 112:o + 20 + 112 + code_size]
        o += 1


def main(raw, psos, out):
    sel = list(csv.DictReader(open(f"{I}/selected.tsv"), delimiter="\t"))
    rows = []
    for s in sel:
        n, key = s["index"], s["key"]
        path = f"{raw}/{n}_{key}.log"
        shaders = dict(x.split(":") for x in s["shaders"].split())  # stage -> hash
        base = dict(index=n, key=key, pipeline_shaders=s["shaders"], early=s["early"],
                    first_use_s=s["first_use_s"], first_use_x=s["first_use_x"], state=s["state"])
        if not os.path.exists(path):
            rows.append(dict(base, note="no log")); continue
        win, made, _ = window(path, n)
        if win is None:
            rows.append(dict(base, note="worker never started it")); continue
        if made is None:
            rows.append(dict(base, note="worker ended before `made`")); continue
        translated = re.findall(r'shader translated stage="(\w+)" hash=([0-9a-f]{16})', "\n".join(win))
        warns = [l for l in win if " WARN " in l or " ERROR " in l]
        bl = blocks(win)
        mine = None
        if os.path.exists(f"{psos}/{key}.pso"):
            mine = open(f"{psos}/{key}.pso", "rb").read()
        real = None
        rp = f"{REAL}/{key[:2]}/{key}.pso"
        if os.path.exists(rp):
            real = open(rp, "rb").read()
        name_eq = "" if (mine is None or real is None) else int(mine[:32] == real[:32])
        per_stage = {}
        for name, d in bl:
            stage = next((st for pre, st in BLOCK_STAGE if name.startswith(pre)), "?")
            per_stage.setdefault(stage, []).append(name)
        for name, d in bl:
            stage = next((st for pre, st in BLOCK_STAGE if name.startswith(pre)), "?")
            note = []
            if len(per_stage[stage]) > 1:
                note.append(f"{len(per_stage[stage])} blocks for this stage")
            h = shaders.get(stage, "")
            if not h:
                note.append("stage not among the pipeline's shaders")
            code_ok = ""
            if mine is not None and "Code size" in d and "Hash" in d:
                code = find_code(mine, int(d["Code size"]), int(d["Hash"]))
                if code is None:
                    code_ok = "code not located in my file"
                elif real is None:
                    code_ok = "no file in the real cache"
                else:
                    code_ok = "yes" if code in real else "NO"
            r = dict(base, made_ms=made[2], made_ok=made[3], stage=stage, dxil_hash=h, radv_name=name,
                     same_name_as_real_cache=name_eq, code_in_real_cache=code_ok,
                     note="; ".join(note + ([f"{len(warns)} warnings"] if warns else [])))
            for k in STATS:
                r[k] = d.get(k, "")
            rows.append(r)
        missing = [st for st in shaders if st not in per_stage]
        if not bl or missing:
            rows.append(dict(base, made_ms=made[2], made_ok=made[3], same_name_as_real_cache=name_eq,
                             note=("no statistics printed" if not bl else "no block for " + ",".join(missing))
                             + (f"; {len(warns)} warnings: " + warns[0][-160:] if warns else "")))
    cols = ["index", "key", "early", "first_use_s", "first_use_x", "state", "pipeline_shaders", "made_ms", "made_ok",
            "stage", "dxil_hash", "radv_name", "same_name_as_real_cache", "code_in_real_cache"] + STATS + ["note"]
    with open(out, "w", newline="") as f:
        w = csv.DictWriter(f, cols, delimiter="\t", extrasaction="ignore", lineterminator="\n")
        w.writeheader()
        for r in rows:
            w.writerow(r)
    print(len(rows), "rows;", sum(1 for r in rows if r.get("stage")), "blocks")


if __name__ == "__main__":
    main(*sys.argv[1:4])
