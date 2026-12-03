#!/usr/bin/env python3
"""Parser y clasificador de listados finales de ACO ("After lowering to hw
instructions") tal como los imprime RADV_DEBUG=asm sin LLVM.

Clasifica cada instrucción final por su papel, siguiendo el flujo de datos
(ids SSA de ACO, y el registro físico cuando el id se perdió en una copia
paralela) hacia adelante hasta sus usos:

  desc   alimenta solo operandos de descriptor (rsrc / sampler) de accesos a memoria
  addr   alimenta solo direcciones/offsets de accesos a memoria (o desc+addr)
  ctl    alimenta solo EXEC / SCC / VCC de saltos (máscaras, condiciones de rama)
  val    alimenta valores (resultado del shader)

Uso: aco.py <log> <índice_pipeline> <nombre_etapa> [--dump out.tsv]
"""
import re
import sys
from collections import Counter, defaultdict

WAITS = {"s_delay_alu", "s_waitcnt", "s_waitcnt_depctr", "s_waitcnt_vscnt", "s_waitcnt_vmcnt",
         "s_waitcnt_lgkmcnt", "s_waitcnt_expcnt", "s_clause", "s_nop", "s_inst_prefetch",
         "s_setprio", "s_wait_event", "s_sendmsg_rtn_b32", "s_sleep"}
BRANCH = re.compile(r"^s_(cbranch_\w+|branch|endpgm|setpc_b64|getpc_b64|code_end)$")

reg_re = re.compile(r"^([sv])\[(\d+)(?:-(\d+))?\]$")
tok_re = re.compile(r"(?:\([a-z0-9]+\))*(-|\|)?%(\d+):([a-z_0-9\[\]\-]+)")


def regs_of(r):
    m = reg_re.match(r)
    if not m:
        return [r]  # scc, vcc, exec, vcc_hi, m0 ...
    a = int(m.group(2))
    b = int(m.group(3) or a)
    return [f"{m.group(1)}{i}" for i in range(a, b + 1)]


def extract(log, index, stage):
    """Las líneas del listado de la etapa `stage` del pipeline `index`."""
    lines = open(log, errors="replace").read().split("\n")
    try:
        a = lines.index(f"at {index}")
    except ValueError:
        sys.exit(f"no 'at {index}' en {log}")
    b = next(i for i in range(a, len(lines)) if lines[i].startswith(f"made {index}"))
    seg = lines[a:b]
    s = next(i for i, l in enumerate(seg) if l == stage)
    s = next(i for i in range(s, len(seg)) if seg[i].startswith("After lowering to hw"))
    out = []
    for l in seg[s + 1:]:
        if l.startswith("\t") or re.match(r"^BB\d+$", l) or l.startswith("/*") or l.startswith("ACO shader stage"):
            out.append(l)
        elif l.strip() == "":
            if out and out[-1].strip() == "":
                break
            out.append(l)
        else:
            break
    return [l for l in out if l.strip()]


class Inst:
    __slots__ = ("n", "block", "text", "op", "defs", "uses", "ops_raw", "cat", "kinds", "users", "srcs", "sub")

    def __init__(self, n, block, text):
        self.n, self.block, self.text = n, block, text
        self.defs = []   # (id, regstr, size)
        self.uses = []   # (id, regstr, operand index)
        self.users = []  # (inst, operand index)
        self.srcs = []   # (operand index, inst)
        self.sub = None
        self.kinds = None
        self.cat = None


def parse(lines):
    insts = []
    block = None
    for l in lines:
        if re.match(r"^BB\d+$", l):
            block = l
            continue
        if not l.startswith("\t"):
            continue
        t = l.strip()
        i = Inst(len(insts), block, t)
        if " = " in t and re.match(r"^[svl]\d+: ", t):
            lhs, rhs = t.split(" = ", 1)
            for d in lhs.split(","):
                d = d.strip()
                m = re.match(r"^([svl]\d+): (?:\([A-Za-z0-9]+\))*%(\d+):(\S+)$", d)
                if m:
                    i.defs.append((int(m.group(2)), m.group(3), m.group(1)))
        else:
            rhs = t
        parts = rhs.split(None, 1)
        i.op = parts[0]
        rest = parts[1] if len(parts) > 1 else ""
        # operandos separados por coma (los atributos van al final separados por espacio)
        ops = [o.strip() for o in rest.split(",")]
        i.ops_raw = ops
        k = 0
        for o in ops:
            for m in tok_re.finditer(o):
                i.uses.append((int(m.group(2)), m.group(3), k))
            k += 1
        insts.append(i)
    return insts


def link(insts):
    """Une cada uso con su definición: por id SSA (en todo el programa), o, si
    el id no se define en el listado (vectores armados, copias paralelas), por
    cada registro físico del operando en ese punto del orden lineal."""
    by_id = {}
    for i in insts:
        for (vid, r, sz) in i.defs:
            if vid != 0:
                by_id[vid] = i
    by_reg = {}
    lanes = {}  # (vgpr, lane) -> productores del SGPR derramado allí
    for i in insts:
        if i.op == "v_writelane_b32_e64" and len(i.ops_raw) >= 3:
            vr = i.ops_raw[2].split(":")[-1].strip()
            lane = i.ops_raw[1].strip()
            data = [u for u in i.uses if u[2] == 0]
            srcs = []
            for (vid, r, k) in data:
                if vid != 0 and vid in by_id:
                    srcs = [by_id[vid]]
                else:
                    srcs = [by_reg[x] for x in regs_of(r) if x in by_reg]
            for s in srcs:
                s.users.append((i, 0))
                i.srcs.append((0, s))
            lanes[(vr, lane)] = i
            continue
        if i.op == "v_readlane_b32_e64" and len(i.ops_raw) >= 2:
            vr = i.ops_raw[0].split(":")[-1].strip()
            lane = i.ops_raw[1].strip()
            w = lanes.get((vr, lane))
            if w is not None:
                w.users.append((i, 0))
                i.srcs.append((0, w))
                for (vid, r, sz) in i.defs:
                    for x in regs_of(r):
                        by_reg[x] = i
                continue
        for (vid, r, k) in i.uses:
            srcs = []
            if vid != 0 and vid in by_id:
                srcs = [by_id[vid]]
            else:
                for x in regs_of(r):
                    s = by_reg.get(x)
                    if s is not None and s not in srcs:
                        srcs.append(s)
            for s in srcs:
                s.users.append((i, k))
                i.srcs.append((k, s))
        for (vid, r, sz) in i.defs:
            for x in regs_of(r):
                by_reg[x] = i


def role(i, k):
    """Papel del operando k de la instrucción i: 'desc', 'addr', 'ctl', 'val' o None (pasa)."""
    op = i.op
    if op.startswith("s_load_") or op.startswith("s_scratch_load"):
        return "via"
    if op.startswith("s_buffer_load") or op.startswith("s_buffer_store"):
        return "desc" if k == 0 else "via"
    if op.startswith("buffer_") or op.startswith("tbuffer_"):
        if k == 0:
            return "desc"
        if k in (1, 2):
            return "addr"
        return "val"
    if op.startswith("image_"):
        if k in (0, 1):
            return "desc"
        return "val"
    if op.startswith("global_") or op.startswith("flat_") or op.startswith("scratch_"):
        return "addr" if k in (0, 1) else "val"
    if op.startswith("ds_"):
        return "val"
    if op.startswith("exp") or op.startswith("s_sendmsg"):
        return "val"
    if any(d[1] == "exec" or d[1].startswith("exec") for d in i.defs):
        return "ctl"
    if op in ("v_readlane_b32_e64", "v_writelane_b32_e64", "v_readlane_b32", "v_writelane_b32"):
        return None
    return None


def classify(insts):
    # tipos alcanzados por cada instrucción (punto fijo sobre usos)
    memo = {}

    def kinds(i, stack=()):
        if i.n in memo:
            return memo[i.n]
        if i.n in stack:
            return set()
        res = set()
        for (u, k) in i.users:
            r = role(u, k)
            if r is None:
                res |= kinds(u, stack + (i.n,))
            elif r == "via":
                ku = kinds(u, stack + (i.n,))
                if ku and ku <= {"desc", "addr"}:
                    res |= ku
                else:
                    res.add("addr")
            else:
                res.add(r)
        if not i.users:
            # sin usos explícitos: su efecto es implícito
            if any(d[1] in ("scc", "vcc", "vcc_lo", "vcc_hi") for d in i.defs) or \
               any(d[1].startswith("exec") for d in i.defs):
                res.add("ctl")
        memo[i.n] = res
        return res

    sys.setrecursionlimit(100000)
    # orden inverso para que los memos se llenen sin recursión profunda
    for i in reversed(insts):
        kinds(i)
    for i in insts:
        i.kinds = memo[i.n]


def category(i, spilled):
    op = i.op
    k = i.kinds or set()
    if op in WAITS or op.startswith("s_waitcnt"):
        return "espera/relleno RDNA3" if op == "s_delay_alu" else "esperas (waitcnt/clause/nop)"
    if BRANCH.match(op):
        return "control: saltos"
    if op in ("v_readlane_b32_e64", "v_writelane_b32_e64") and spilled:
        return "derrame SGPR (readlane/writelane)"
    if any(d[1].startswith("exec") for d in i.defs):
        return "control: máscara EXEC"
    is_copy = (op in ("s_mov_b32", "s_mov_b64", "v_mov_b32", "s_movk_i32", "v_mov_b64", "v_lshlrev_b64")
               and all(d[0] == 0 for d in i.defs) and i.defs)
    mem = (op.startswith("s_load") or op.startswith("s_buffer_load") or op.startswith("buffer_")
           or op.startswith("tbuffer_") or op.startswith("image_") or op.startswith("global_")
           or op.startswith("ds_") or op.startswith("exp") or op.startswith("s_buffer_store"))
    if mem:
        if "desc" in k and "val" not in k and not op.startswith("buffer_") and not op.startswith("image_"):
            return "memoria: carga de descriptor/registro"
        if op.startswith("s_buffer_load") or op.startswith("s_load"):
            return "memoria: carga escalar de datos (constantes)"
        if op.startswith("ds_"):
            return "memoria: LDS"
        if op.startswith("exp"):
            return "memoria: export"
        return "memoria: acceso vectorial (buffer/image)"
    if is_copy:
        return "copias (RA/phi)"
    if not k:
        return "valor" if op.startswith("v_") else "otros/sin uso"
    if "val" in k:
        return "valor"
    if "desc" in k:
        return "descriptor: cálculo"
    if "addr" in k:
        return "dirección/offset"
    return "control: condición"


def unit(op):
    if op.startswith("v_"):
        return "VALU"
    if op.startswith("s_"):
        return "SALU"
    return "MEM"


def analyse(log, index, stage, spilled=None):
    lines = extract(log, index, stage)
    insts = parse(lines)
    link(insts)
    classify(insts)
    if spilled is None:
        spilled = True
    for i in insts:
        i.cat = category(i, spilled)
    return insts


if __name__ == "__main__":
    log, index, stage = sys.argv[1], sys.argv[2], sys.argv[3]
    insts = analyse(log, index, stage)
    c = Counter(i.cat for i in insts)
    cu = Counter((i.cat, unit(i.op)) for i in insts)
    n = len(insts)
    for cat, v in c.most_common():
        print(f"{cat:45s} {v:6d} {100*v/n:5.1f}%  " +
              " ".join(f"{u}={cu[(cat,u)]}" for u in ("VALU", "SALU", "MEM") if cu[(cat, u)]))
    print("total", n)
    if "--dump" in sys.argv:
        out = sys.argv[sys.argv.index("--dump") + 1]
        with open(out, "w") as f:
            for i in insts:
                f.write(f"{i.n}\t{i.block}\t{i.cat}\t{','.join(sorted(i.kinds or []))}\t{i.text}\n")
