#!/usr/bin/env python3
"""asm.py <raw-asm dir> <out.tsv>
From the logs of the second pass (RADV_DEBUG=shaderstats,asm,vs,gs,ps,mesh,cs): the count of each
instruction of the final program ACO prints ("After lowering to hw instructions"), per shader of the
target pipeline, with the Hash RADV's statistics give for it (to tie it to the first pass)."""
import collections, csv, re, sys
sys.path.insert(0, "/tmp/opencode/isa/scripts")
from parse import window, blocks

I = "/tmp/opencode/isa"
NAMES = ("Compute Shader", "Mesh Shader", "Vertex Shader", "Pixel Shader", "Geometry Shader", "Task Shader")


def listings(win):
    out = []
    i = 0
    while i < len(win) - 1:
        if win[i].startswith(NAMES) and win[i + 1] == "disasm:":
            name = win[i]
            ops = collections.Counter()
            i += 2
            started = False
            while i < len(win):
                l = win[i]
                if l.startswith("BB"):
                    started = True
                elif started and l.startswith("\t"):
                    t = l.strip()
                    if " = " in t:
                        t = t.split(" = ", 1)[1]
                    ops[t.split()[0]] += 1
                elif started and l == "" and i + 1 < len(win) and win[i + 1] == "":
                    break
                elif l.startswith(NAMES) or l == "*** SHADER STATS ***":
                    i -= 1
                    break
                i += 1
            out.append((name, ops))
        i += 1
    return out


def main(raw, out):
    sel = list(csv.DictReader(open(f"{I}/selected.tsv"), delimiter="\t"))
    rows = []
    allops = collections.Counter()
    for s in sel:
        n, key = s["index"], s["key"]
        try:
            win, made, _ = window(f"{raw}/{n}_{key}.log", n)
        except FileNotFoundError:
            continue
        if not win or not made:
            continue
        stats = blocks(win)
        ls = listings(win)
        for name, ops in ls:
            # RADV merges a vertex shader into the geometry stage: one program, listed under both names.
            sname = "Geometry Shader" if name.endswith("+ Geometry Shader") else name
            same = [d for nm, d in stats if nm == sname]
            d = same[0] if len(same) == 1 and sum(1 for nm, _ in ls if nm == name) == 1 else {}
            total = sum(ops.values())
            # The assembler adds s_inst_prefetch and loop-aligning s_nop after the statistics are taken.
            added = total - int(d["Instructions"]) if d else None
            # (and, in the largest programs, what a branch too long for its 16-bit offset needs).
            ok = d != {} and 0 <= added - ops.get("s_inst_prefetch", 0) <= ops.get("s_nop", 0) + 16
            rows.append(dict(index=n, key=key, radv_name=sname, Hash=d.get("Hash", ""),
                             stats_instructions=d.get("Instructions", ""), listed=total,
                             listing_matches=int(ok), ops=ops))
            allops.update(ops)
    names = [k for k, _ in allops.most_common()]
    with open(out, "w") as f:
        f.write("\t".join(["index", "key", "radv_name", "Hash", "stats_instructions", "listed", "listing_matches"] + names) + "\n")
        for r in rows:
            f.write("\t".join([r["index"], r["key"], r["radv_name"], r["Hash"], r["stats_instructions"], str(r["listed"]),
                               str(r["listing_matches"])] + [str(r["ops"].get(k, 0)) for k in names]) + "\n")
    print(len(rows), "listings;", sum(r["listing_matches"] for r in rows), "match the statistics' count;", len(names), "opcodes")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
