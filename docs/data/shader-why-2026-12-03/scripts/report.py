#!/usr/bin/env python3
"""Para cada shader elegido: clasifica el listado final (classify2), cuenta el
código de consola por grupos, y escribe el archivo lado a lado anotado.
Salida: /home/emilianolx/victorylinux/runs/isa-why/shaders/<hash>.txt y summary.tsv"""
import glob
import os
import re
import sys
from collections import Counter

sys.path.insert(0, "/tmp/opencode/isa-why")
import aco
import classify2

W = "/tmp/opencode/isa-why"
OUT = "/home/emilianolx/victorylinux/runs/isa-why"
RAW = "/home/emilianolx/victorylinux/runs/isa-compare/raw-asm/"
CENSUS = "/home/emilianolx/victorylinux/runs/alu-data/"

CHOSEN = [
    ("68104244ed09848e", "mesh", "MS_VS_TransformD_c5fd36bb", "geom_mesh", "69638", "Mesh Shader as NGG"),
    ("172b41131a67e744", "mesh", "MS_VS_Transform_4dbafe93", "geom_mesh", "63632", "Mesh Shader as NGG"),
    ("9b71eab7691c71b8", "mesh", "MS_VS_CascadeShadows_drawTexture_65459485", "shadows", "71547", "Mesh Shader as NGG"),
    ("a1d865bdfb3559eb", "compute", "CS_PedStandardSkinning_3_15f19d85", "characters_cs", "696", "Compute Shader"),
    ("8f127118e842fa35", "pixel", "PS_DeferredTextured_c5fd36bb", "geom_mesh (pixel de 68104244)", "69638", "Pixel Shader"),
    ("071749f385c35640", "compute", "CS_RaytracingResolve_c2566347", "rt_vbuffer", "1907", "Compute Shader"),
]


def console_groups(path):
    g = Counter()
    dwords = 0
    lines = []
    for l in open(path, errors="replace"):
        m = re.match(r"^\s+([0-9a-f]{6}): ((?:[0-9A-F]{8} ?)+)\s+(\S+)(.*)$", l.rstrip("\n"))
        if not m:
            continue
        op = m.group(3)
        if op.startswith("s_load"):
            k = "carga de descriptor (s_load)"
        elif op.startswith("s_buffer_load"):
            k = "carga escalar de constantes (s_buffer_load)"
            n = re.search(r"x(\d+)$", op)
            dwords += int(n.group(1)) if n else 1
        elif op.startswith(("buffer_", "tbuffer_", "image_", "global_", "ds_", "exp", "flat_", "scratch_")):
            k = "memoria vectorial / LDS / export"
        elif op.startswith(("s_waitcnt", "s_nop", "s_inst_prefetch", "s_clause", "v_nop", "s_setprio", "s_code_end")):
            k = "esperas/relleno"
        elif op.startswith(("s_cbranch", "s_branch", "s_endpgm", "s_setpc", "s_getpc")):
            k = "saltos"
        elif op.startswith(("s_and_saveexec", "s_or_saveexec", "s_andn2_saveexec", "v_cmpx")) or \
                re.search(r"\bexec\b", m.group(4) or "") and op.startswith("s_"):
            k = "máscara EXEC"
        elif op.startswith("v_"):
            k = "VALU"
        elif op.startswith("s_"):
            k = "SALU"
        else:
            k = "otros"
        g[k] += 1
        lines.append((k, l.rstrip("\n")))
    return g, dwords, lines


def census_row(h, f="opt63_after_origin.tsv"):
    for l in open(CENSUS + f, errors="replace"):
        if f"#{h}" in l:
            return dict(kv.split("=", 1) for kv in l.rstrip("\n").split("\t")[1:] if "=" in kv)
    return {}


def main():
    os.makedirs(OUT + "/shaders", exist_ok=True)
    summ = open(OUT + "/data/summary.tsv", "w")
    summ.write("dxil_hash\tname\tcategoria\tfinal\tpct\tVALU\tSALU\tMEM\n")
    allc = {}
    for (h, stage, name, fam, idx, st) in CHOSEN:
        log = glob.glob(RAW + idx + "_*.log")[0]
        insts = aco.analyse(log, idx, st)
        out = classify2.run(insts, True)
        ex = classify2.extras(insts)
        sp = classify2.spill_attr(insts)
        tot, dups, groups = classify2.dup_records(insts)
        cpath = glob.glob(f"{W}/console_{h}.*.txt")[0]
        cg, cdw, clines = console_groups(cpath)
        c63 = census_row(h)
        c0 = census_row(h, "opt0.tsv")
        n = len(insts)
        allc[h] = (name, out, n, cg, cdw, c63)
        with open(f"{OUT}/shaders/{h}.txt", "w") as f:
            f.write(f"# {h} {stage} {name} ({fam})\n")
            f.write(f"# pipeline {idx} ({os.path.basename(log)}), bloque '{st}'\n\n")
            f.write("## Resumen\n\n")
            f.write(f"Consola (desensamblado GFX10, decodificado entero): {sum(cg.values())} instrucciones; "
                    f"censo (alcanzables): {c63.get('c_total')}\n")
            for k, v in cg.most_common():
                f.write(f"  {k:45s} {v:6d}\n")
            f.write(f"  (dwords leídos por s_buffer_load: {cdw})\n\n")
            f.write(f"DXIL del traductor (censo por categoría, VICTORY_SHADER_OPT=63; entre paréntesis sin limpieza, OPT=0):\n")
            for k in ("total", "arith", "math_call", "bitcast", "cast", "select", "guard_select", "phi", "extract",
                      "buffer_load", "cbuffer_load", "texture_read", "buffer_store", "handle", "clamp", "wave_op",
                      "io_other", "blocks"):
                f.write(f"  {k:14s} {c63.get(k, '?'):>7s} ({c0.get(k, '?')})\n")
            f.write(f"\nFinal (ACO, {n} instrucciones en el listado):\n")
            for k in classify2.CATS:
                cu = Counter(aco.unit(i.op) for i in insts if i.sub == k)
                f.write(f"  {k:55s} {out[k]:6d} {100*out[k]/n:5.1f}%  " +
                        " ".join(f"{u}={cu[u]}" for u in ("VALU", "SALU", "MEM") if cu[u]) + "\n")
                summ.write(f"{h}\t{name}\t{k}\t{out[k]}\t{100*out[k]/n:.1f}\t{cu['VALU']}\t{cu['SALU']}\t{cu['MEM']}\n")
            f.write("\nPatrones:\n")
            for k, v in sorted(ex.items()):
                f.write(f"  {k}: {v}\n")
            f.write(f"  cargas x4 de la maquinaria de vistas: {tot}; repetidas con el mismo offset SSA: {dups}\n")
            if sp:
                f.write("\nDe dónde vienen los SGPR derramados (v_writelane), por categoría del productor:\n")
                for k, v in sp.most_common():
                    f.write(f"  {v:5d} {k}\n")
            f.write("\n## 1. Consola (GFX10), con grupo\n\n")
            for k, l in clines:
                f.write(f"{k[:22]:22s} | {l.strip()}\n")
            f.write("\n## 2. Final (ACO, GFX11), con categoría y a qué alimenta (desc/addr/ctl/val)\n\n")
            for i in insts:
                f.write(f"{(i.sub or '?')[:1]} {','.join(sorted(i.kinds or [])):14s} {i.block:5s} | {i.text}\n")
    summ.close()
    # tabla resumen
    print("| categoría | " + " | ".join(allc[h][0][:22] for h in allc) + " | promedio % |")
    for k in classify2.CATS:
        pcts = [100 * allc[h][1][k] / allc[h][2] for h in allc]
        print(f"| {k} | " + " | ".join(f"{allc[h][1][k]} ({p:.1f} %)" for h, p in zip(allc, pcts)) +
              f" | {sum(pcts)/len(pcts):.1f} |")
    print("| total final | " + " | ".join(str(allc[h][2]) for h in allc) + " | |")
    print("| consola (censo) | " + " | ".join(str(allc[h][5].get("c_total")) for h in allc) + " | |")
    for h in allc:
        print(h, dict(allc[h][3]), "dwords", allc[h][4])


main()
