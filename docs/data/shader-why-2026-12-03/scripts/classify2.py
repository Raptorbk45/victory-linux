#!/usr/bin/env python3
"""Clasificación final por origen de las instrucciones de un listado de ACO
(sobre aco.py), con las subcategorías que se pueden atribuir al traductor.

Categorías finales (una por instrucción):
  A  vista: búsqueda (registro -> tabla -> bloque -> descriptor) y su base/longitud
  B  vista: chequeo de límites por acceso (offset+alcance < len ? offset : -16 / 0)
  C  constantes: cargas escalares dword a dword (s_buffer_load_dword de datos)
  D  memoria vectorial y LDS y export (equivalente a la consola)
  E  dirección/offset propio (aritmética de direcciones sin relación con las vistas)
  F  valor: trabajo del shader (VALU / SALU)
  G  control: saltos, EXEC, condiciones
  H  copias de registros (RA / phi), y copias de SCC
  I  derrame de SGPR a lanes de VGPR (v_writelane / v_readlane)
  J  s_delay_alu (RDNA3)
  K  esperas: s_waitcnt*, s_clause, s_nop, prefetch
"""
import re
import sys
from collections import Counter, defaultdict

import aco

SEL = ("s_cselect_b32", "v_cndmask_b32", "s_cselect_b64")
CMP = re.compile(r"^(s_cmpk?_|v_cmp_|v_cmpx_)")
ALU = re.compile(r"^[sv]_")
HASH_K = {"0x9e3779b1", "0x85ebca77", "0x2c1b3c6d", "0x7feb352d", "0x846ca68b", "0xc2b2ae3d"}

CATS = [
    "A vista: búsqueda (registro/tabla/bloque/descriptor)",
    "B vista: chequeo de límites por acceso",
    "C constantes: cargas escalares de datos",
    "D memoria vectorial / LDS / export",
    "E dirección/offset propio",
    "F valor (trabajo del shader)",
    "G control (saltos, EXEC, condiciones)",
    "H copias (RA/phi, SCC)",
    "I derrame SGPR (v_writelane/v_readlane)",
    "J s_delay_alu (RDNA3)",
    "K esperas (waitcnt/clause/nop)",
]


def literal(tok):
    tok = tok.strip()
    m = re.match(r"^(-?(?:0x[0-9a-f]+|\d+))$", tok)
    return m.group(1) if m else None


def is_mem(op):
    return (op.startswith("s_load") or op.startswith("s_buffer_load") or op.startswith("buffer_")
            or op.startswith("tbuffer_") or op.startswith("image_") or op.startswith("global_")
            or op.startswith("ds_") or op.startswith("exp") or op.startswith("scratch_"))


def run(insts, spilled):
    # 1. cargas de la maquinaria de vistas: lo que aco.py clasificó como carga de descriptor
    view_load = {i.n for i in insts if i.cat == "memoria: carga de descriptor/registro"}
    # 2. contaminación hacia adelante desde esas cargas (ALU no-valor)
    tainted = set(view_load)
    for i in insts:  # orden lineal; los bucles se cubren con una segunda pasada
        pass
    for _ in range(3):
        for i in insts:
            if i.n in tainted:
                continue
            if not ALU.match(i.op) or is_mem(i.op):
                continue
            if "val" in (i.kinds or set()):
                continue
            if any(s.n in tainted for (_, s) in i.srcs):
                tainted.add(i.n)
    # 2b. hacia atrás: lo que solo alimenta la maquinaria (el localizador del registro)
    changed = True
    while changed:
        changed = False
        for i in insts:
            if i.n in tainted or not ALU.match(i.op) or is_mem(i.op):
                continue
            if "val" in (i.kinds or set()) or i.cat.startswith(("copias", "control", "espera", "derrame")):
                continue
            if i.users and all(u.n in tainted for (u, _) in i.users):
                tainted.add(i.n)
                changed = True
    # 3. chequeos de límites
    bsel = set()
    for i in insts:
        if i.op in SEL and any(o.strip().split(" ")[0] in ("-16", "0xfffffff0") for o in i.ops_raw):
            bsel.add(i.n)
    bcmp = set()
    lens = Counter()
    for i in insts:
        if CMP.match(i.op) and i.users and all(u.n in bsel for (u, _) in i.users):
            bcmp.add(i.n)
            for (_, s) in i.srcs:
                if s.n in tainted:
                    lens[s.n] += 1
    # selects a 0 de dwords fuera del registro (raw_dwords) y su comparación
    zsel = set()
    for i in insts:
        if i.op in SEL and any(literal(o.split(" ")[0]) == "0" for o in i.ops_raw):
            for (_, s) in i.srcs:
                if CMP.match(s.op) and any(x.n in lens for (_, x) in s.srcs):
                    zsel.add(i.n)
                    bcmp.add(s.n)
    bounds = bsel | bcmp | zsel
    # sumas offset+alcance usadas solo por comparaciones de límites, y base+offset (at())
    changed = True
    while changed:
        changed = False
        for i in insts:
            if i.n in bounds or not ALU.match(i.op) or "val" in (i.kinds or set()):
                continue
            if i.op.startswith(("s_add", "v_add", "s_addk")) and i.users and \
               all(u.n in bounds for (u, _) in i.users):
                bounds.add(i.n)
                changed = True
    # 4. asignación final
    out = Counter()
    for i in insts:
        c = i.cat
        op = i.op
        if c == "espera/relleno RDNA3":
            cat = CATS[9]
        elif c.startswith("esperas"):
            cat = CATS[10]
        elif c.startswith("derrame"):
            cat = CATS[8]
        elif c.startswith("copias"):
            cat = CATS[7]
        elif c.startswith("control"):
            cat = CATS[6]
        elif i.n in bounds and "val" not in (i.kinds or set()):
            cat = CATS[1]
        elif c == "memoria: carga de descriptor/registro":
            cat = CATS[0]
        elif c == "memoria: carga escalar de datos (constantes)":
            cat = CATS[2]
        elif c.startswith("memoria"):
            cat = CATS[3]
        elif c in ("descriptor: cálculo",):
            cat = CATS[0]
        elif c == "dirección/offset":
            cat = CATS[0] if i.n in tainted else CATS[4]
        elif c == "valor":
            cat = CATS[5]
        else:
            cat = CATS[5] if op.startswith("v_") else CATS[6]
        i.sub = cat
        out[cat] += 1
    return out


def extras(insts):
    """Conteos de patrones que se atribuyen a funciones concretas del traductor."""
    e = Counter()
    for i in insts:
        t = i.text
        if i.op == "s_buffer_load_dwordx4" and i.sub and i.sub.startswith("A"):
            e["A: s_buffer_load_dwordx4 de la maquinaria (registro/tabla/lugares)"] += 1
        if i.op.startswith("s_load_dwordx") and i.sub and i.sub.startswith("A"):
            e[f"A: {i.op} de descriptor del heap"] += 1
        if any(k in t for k in HASH_K):
            e["A: multiplicaciones del hash de record_slot (texturas/tipadas)"] += 1
        if "0x45495676" in t:
            e["A: comparaciones con RECORD_TAG 'vVIE'"] += 1
        if i.op == "s_mov_b32" and i.defs and i.defs[0][0] == 0 and ":scc" in t.split("=", 1)[1]:
            e["H: copia de SCC a SGPR"] += 1
        if i.op == "s_cmp_lg_i32" and i.defs and i.defs[0][0] == 0 and i.defs[0][1] == "scc":
            e["H: SCC rehecho desde SGPR (s_cmp_lg x,0)"] += 1
        if i.op == "s_mul_i32" and ":scc" in t.split("=", 1)[1]:
            e["s_mul_i32 por SCC (select de bit como multiplicación)"] += 1
        if i.op == "s_buffer_load_dword":
            e["C/A: s_buffer_load_dword (un dword)"] += 1
        if i.op == "v_mul_legacy_f32":
            e["F: v_mul_legacy_f32 (una instrucción)"] += 1
        if i.op in ("v_readfirstlane_b32",):
            e["F: v_readfirstlane_b32"] += 1
    return e


def dup_records(insts):
    """Cargas de la maquinaria repetidas con el mismo offset (mismo valor SSA)."""
    groups = defaultdict(list)
    for i in insts:
        if i.op.startswith("s_buffer_load_dwordx4") and i.sub and i.sub.startswith("A"):
            off = [s.n for (k, s) in i.srcs if k == 1]
            rs = [s.n for (k, s) in i.srcs if k == 0]
            m = re.search(r"s_buffer_load_dwordx4 (%\d+):\S+, (%\d+|[-0-9a-fx]+)", i.text)
            key = (tuple(rs), tuple(off) if off else (m.group(2) if m else None,))
            groups[key].append(i)
    total = sum(len(v) for v in groups.values())
    dups = sum(len(v) - 1 for v in groups.values())
    return total, dups, groups


if __name__ == "__main__":
    log, index, stage = sys.argv[1], sys.argv[2], sys.argv[3]
    insts = aco.analyse(log, index, stage)
    out = run(insts, True)
    n = len(insts)
    for cat in CATS:
        v = out[cat]
        cu = Counter(aco.unit(i.op) for i in insts if i.sub == cat)
        print(f"{cat:55s} {v:6d} {100*v/n:5.1f}%  " + " ".join(f"{u}={cu[u]}" for u in ("VALU", "SALU", "MEM") if cu[u]))
    print("total", n)
    for k, v in sorted(extras(insts).items()):
        print(f"  {k}: {v}")
    t, d, g = dup_records(insts)
    print(f"  cargas x4 de la maquinaria: {t}, repetidas con el mismo offset: {d}")
    if "--dump" in sys.argv:
        with open(sys.argv[sys.argv.index("--dump") + 1], "w") as f:
            for i in insts:
                f.write(f"{i.n}\t{i.block}\t{i.sub}\t{','.join(sorted(i.kinds or []))}\t{i.text}\n")


def spill_attr(insts):
    """Qué valores se derraman: categoría de la instrucción que produjo el SGPR de cada v_writelane."""
    c = Counter()
    for i in insts:
        if i.op == "v_writelane_b32_e64":
            ps = [s for (k, s) in i.srcs if k == 0]
            if not ps:
                c["(entrada del programa / sin productor en el listado)"] += 1
                continue
            p = ps[0]
            # a través de copias: el productor original
            seen = 0
            while p.sub and (p.sub.startswith("H") or p.sub.startswith("I")) and seen < 20:
                q = [s for (k, s) in p.srcs if k == 0]
                if not q:
                    break
                p, seen = q[0], seen + 1
            c[(p.sub or "?")[:60] + ("  [" + p.op + "]" if p.op.startswith("s_load") or p.op.startswith("s_buffer_load") else "")] += 1
    return c
