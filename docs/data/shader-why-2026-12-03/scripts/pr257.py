#!/usr/bin/env python3
"""Estimación de PR 257 (legacy multiply en la forma que Mesa hace una
instrucción) sobre los listados finales: cuenta los productos que quedaron
como v_mul_f32 + v_cmp_*_f32 contra 0 + v_cndmask a 0 (la forma `a == 0 ? 0 : a*b`
de lower.rs legacy_mul con un factor finito conocido). PR 257 los deja en una
v_mul_dx9_zero_f32 (v_mul_legacy_f32): ahorra el compare y el select de cada uno
(el s_delay_alu que los separa, aparte).
Uso: pr257.py [hash...]   (sin args: los 72 objetivos)"""
import csv
import glob
import re
import sys
from collections import Counter

sys.path.insert(0, "/tmp/opencode/isa-why")
import aco

RES = "/home/emilianolx/victorylinux/.scratch/victory-xmem/docs/data/shader-cost-2026-12-03/results.tsv"
RAW = "/home/emilianolx/victorylinux/runs/isa-compare/raw-asm/"
MUL = re.compile(r"^v_(dual_)?mul_f32")
FCMP = re.compile(r"^v_cmp_(eq|neq|lg|nlg)_f32")


def zero_op(i):
    return any(o.strip().split(" ")[0] in ("0", "0.0", "-0", "0x80000000") for o in i.ops_raw)


def count(insts):
    n = 0
    cmps = set()
    for i in insts:
        if not i.op.startswith(("v_cndmask_b32", "v_dual_cndmask_b32")) or not zero_op(i):
            continue
        srcs = {k: s for (k, s) in i.srcs}
        vals = [s for (k, s) in i.srcs if MUL.match(s.op)]
        conds = [s for (k, s) in i.srcs if FCMP.match(s.op) and zero_op(s)]
        if vals and conds:
            n += 1
            cmps.add(conds[0].n)
    return n, len(cmps)


if __name__ == "__main__":
    want0 = set(sys.argv[1:])
    rows = [x for x in csv.DictReader(open(RES), delimiter="\t") if x["role"] == "target" or x["dxil_hash"] in want0]
    want = set(sys.argv[1:])
    tot = Counter()
    for x in rows:
        if want and x["dxil_hash"] not in want:
            continue
        try:
            ins = aco.analyse(glob.glob(RAW + x["pipeline_index"] + "_*.log")[0], x["pipeline_index"], x["radv_name"])
        except Exception:
            continue
        sel, cmps = count(ins)
        legacy = sum(1 for i in ins if i.op in ("v_mul_legacy_f32", "v_dual_mul_dx9_zero_f32", "v_mul_dx9_zero_f32"))
        tot["sel"] += sel
        tot["cmp"] += cmps
        tot["final"] += len(ins)
        tot["legacy1"] += legacy
        if want:
            print(x["dxil_hash"], x["name"], "selects", sel, "compares", cmps, "ahorro≈", sel + cmps, "de", len(ins),
                  f"({100*(sel+cmps)/len(ins):.2f} %)", "legacy de una instrucción ya:", legacy)
    print("total", dict(tot), f"ahorro≈{tot['sel']+tot['cmp']} ({100*(tot['sel']+tot['cmp'])/max(1,tot['final']):.2f} %)")
