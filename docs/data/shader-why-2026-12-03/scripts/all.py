#!/usr/bin/env python3
"""classify2 sobre todos los shaders de results.tsv (pipeline representativo).
Salida: all.tsv (una fila por shader, una columna por categoría) y totales."""
import csv
import glob
import sys
from collections import Counter

sys.path.insert(0, "/tmp/opencode/isa-why")
import aco
import classify2

RES = "/home/emilianolx/victorylinux/.scratch/victory-xmem/docs/data/shader-cost-2026-12-03/results.tsv"
RAW = "/home/emilianolx/victorylinux/runs/isa-compare/raw-asm/"
rows = list(csv.DictReader(open(RES), delimiter="\t"))
only = sys.argv[1] if len(sys.argv) > 1 else None
out = open("/tmp/opencode/isa-why/all.tsv", "w")
keys = [c[0] for c in classify2.CATS]
out.write("dxil_hash\tstage\tname\tfamily\trole\tconsole\tfinal\t" + "\t".join(keys) +
          "\tx4_machinery\tx4_dups\tsbuf_dword\tspill_from_A\tspill_from_C\tspill_total\tscc_copies\n")
tot = {}
for r in rows:
    if only and r["role"] != only:
        continue
    log = glob.glob(RAW + r["pipeline_index"] + "_*.log")[0]
    try:
        insts = aco.analyse(log, r["pipeline_index"], r["radv_name"])
    except Exception as e:  # noqa
        print("skip", r["dxil_hash"], e, file=sys.stderr)
        continue
    o = classify2.run(insts, True)
    t, d, _ = classify2.dup_records(insts)
    ex = classify2.extras(insts)
    sp = classify2.spill_attr(insts)
    sa = sum(v for k, v in sp.items() if k.startswith("A"))
    sc = sum(v for k, v in sp.items() if k.startswith("C"))
    st = sum(sp.values())
    vals = [o[c] for c in classify2.CATS]
    out.write("\t".join([r["dxil_hash"], r["stage"], r["name"], r["family"], r["role"], r["console_instr"],
                         str(len(insts))] + [str(v) for v in vals] +
                        [str(t), str(d), str(ex["C/A: s_buffer_load_dword (un dword)"]), str(sa), str(sc), str(st),
                         str(ex["H: copia de SCC a SGPR"])]) + "\n")
    out.flush()
    g = tot.setdefault(r["role"], Counter())
    g["console"] += int(r["console_instr"])
    g["final"] += len(insts)
    for c, v in zip(keys, vals):
        g[c] += v
    g["dups"] += d
    g["x4"] += t
    g["spillA"] += sa
    g["spillC"] += sc
    g["spill"] += st
for role, g in tot.items():
    print(role, dict(g))
