#!/usr/bin/env python3
"""SALU/VALU/MEM del código final por categoría (classify2), sumado sobre los 72 objetivos medibles."""
import csv, glob, sys
from collections import Counter
sys.path.insert(0, "/tmp/opencode/isa-why")
import aco, classify2
RES = "/home/emilianolx/victorylinux/.scratch/victory-xmem/docs/data/shader-cost-2026-12-03/results.tsv"
RAW = "/home/emilianolx/victorylinux/runs/isa-compare/raw-asm/"
tot = Counter()
for r in csv.DictReader(open(RES), delimiter="\t"):
    if r["role"] != "target":
        continue
    try:
        ins = aco.analyse(glob.glob(RAW + r["pipeline_index"] + "_*.log")[0], r["pipeline_index"], r["radv_name"])
    except Exception:
        continue
    classify2.run(ins, True)
    for i in ins:
        u = aco.unit(i.op)
        if i.op.startswith(("s_load", "s_buffer_load")):
            u = "SMEM"
        elif aco.BRANCH.match(i.op):
            u = "BRANCH"
        elif i.sub[0] in "JK":
            u = "WAIT"
        tot[(i.sub[0], u)] += 1
for u in ("SALU", "VALU", "MEM", "SMEM", "BRANCH", "WAIT"):
    s = sum(v for (c, uu), v in tot.items() if uu == u)
    print(u, s, " ".join(f"{c}={tot[(c, u)]}" for c in "ABCDEFGHIJK"))
