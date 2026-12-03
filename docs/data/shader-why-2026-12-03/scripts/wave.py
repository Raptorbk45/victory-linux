#!/usr/bin/env python3
"""Tamaño de onda final (del listado de ACO: EXEC de 64 bits = wave64) contra
el de la consola (columna console_wave64 del censo), para los shaders de
results.tsv en su pipeline representativo; y cuántas instrucciones de lane
(v_readlane/v_writelane) y SGPR derramados tiene cada uno.
Salida: wave.tsv"""
import csv
import glob
import re
import sys
from collections import Counter

sys.path.insert(0, "/tmp/opencode/isa-why")
import aco

RES = "/home/emilianolx/victorylinux/.scratch/victory-xmem/docs/data/shader-cost-2026-12-03/results.tsv"
RAW = "/home/emilianolx/victorylinux/runs/isa-compare/raw-asm/"
rows = list(csv.DictReader(open(RES), delimiter="\t"))
out = open("/tmp/opencode/isa-why/wave.tsv", "w")
cols = ["dxil_hash", "stage", "name", "family", "role", "console_wave64", "host_wave", "final_instr",
        "readlane", "writelane", "spilled_sgprs", "pre_sched_sgprs", "readfirstlane"]
out.write("\t".join(cols) + "\n")
tally = Counter()
for r in rows:
    log = glob.glob(RAW + r["pipeline_index"] + "_*.log")[0]
    try:
        lines = aco.extract(log, r["pipeline_index"], r["radv_name"])
    except StopIteration:
        continue
    text = "\n".join(lines)
    w64 = len(re.findall(r"s2: %\d+:exec\b", text)) + len(re.findall(r"_b64 .*exec|exec = s_\w+_b64|:exec,", text))
    w32 = len(re.findall(r"exec_lo", text))
    host = 64 if w64 > w32 else 32 if w32 else 0
    if host == 0:
        c64 = len(re.findall(r"s2: [^=]*= v_cmp", text)) + len(re.findall(r"v_cndmask_b32 [^\n]*s\[\d+-\d+\]", text))
        c32 = len(re.findall(r"s1: [^=]*= v_cmp", text))
        host = 64 if c64 > c32 else 32 if c32 else 0
    c = Counter(l.split("=", 1)[-1].split()[0] if "=" in l else l.split()[0] for l in lines if l.startswith("\t"))
    vals = [r["dxil_hash"], r["stage"], r["name"], r["family"], r["role"], r["console_wave64"], str(host),
            r["final_instr"], str(c["v_readlane_b32_e64"]), str(c["v_writelane_b32_e64"]),
            r["final_spilled_sgprs"], r["final_pre_sched_sgprs"], str(c["v_readfirstlane_b32"])]
    out.write("\t".join(vals) + "\n")
    tally[(r["role"], r["stage"], r["console_wave64"], host)] += 1
for k, v in sorted(tally.items()):
    print(k, v)
