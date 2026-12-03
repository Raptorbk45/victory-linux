#!/usr/bin/env python3
"""build.py: results.tsv, variants.tsv and the tables of the README from blocks.tsv (first pass),
asm.tsv (second pass), targets.tsv and the census."""
import collections, csv, statistics, sys

I = "/tmp/opencode/isa"
OUT = "/home/emilianolx/victorylinux/runs/isa-compare"
CENSUS = "/home/emilianolx/victorylinux/runs/alu-data/opt63_after_origin.tsv"
STATS = ["Code size", "Instructions", "Copies", "Branches", "VALU", "SALU", "VMEM", "SMEM", "VOPD",
         "VMEM Clause", "SMEM Clause", "Latency", "Inverse Throughput", "SGPRs", "VGPRs",
         "Spilled SGPRs", "Spilled VGPRs", "Pre-Sched SGPRs", "Pre-Sched VGPRs", "LDS size",
         "Scratch size", "Subgroups per SIMD", "Combined inputs", "Combined outputs", "Hash"]
COL = {k: "final_" + k.lower().replace(" ", "_").replace("-", "_") for k in STATS}
COL["Instructions"] = "final_instr"
COL["Code size"] = "final_code_size"
C_KEYS = ["c_total", "c_valu", "c_sop", "c_smem", "c_buffer", "c_image", "c_ds", "c_sopp", "c_other", "total", "wave64"]
ASM_OPS = ["s_delay_alu", "s_waitcnt", "s_waitcnt_depctr", "s_wait_event", "s_clause", "s_nop", "s_setprio"]

census = {}
for l in open(CENSUS):
    f = l.rstrip("\n").split("\t")
    lab = f[0].split(" ")
    h = next((x[1:] for x in lab if x.startswith("#")), None)
    name = next((x for x in lab if x.endswith("_Wrapped")), lab[1] if len(lab) > 1 else "")
    d = dict(x.split("=", 1) for x in f[1:] if "=" in x)
    d["name"] = name.removesuffix("_Wrapped")
    d["stage_census"] = lab[-1]
    census[h] = d

targets = list(csv.DictReader(open(f"{I}/targets.tsv"), delimiter="\t"))
T = {t["dxil_hash"]: t for t in targets}

asm = {}
try:
    for r in csv.DictReader(open(f"{I}/asm.tsv"), delimiter="\t"):
        asm[(r["index"], r["radv_name"], r["Hash"])] = r
except FileNotFoundError:
    pass

# blocks -> measurements (one per shader per pipeline)
meas = []
by_pipe = collections.defaultdict(list)
for r in csv.DictReader(open(f"{I}/blocks.tsv"), delimiter="\t"):
    if r["stage"]:
        by_pipe[r["index"]].append(r)
for idx, rs in by_pipe.items():
    shaders = dict(x.split(":") for x in rs[0]["pipeline_shaders"].split())
    stages = {r["stage"] for r in rs}
    for r in rs:
        r = dict(r)
        r["attrib"] = ""
        if r["stage"] == "geometry" and "vertex" in shaders and "vertex" not in stages \
                and sum(1 for x in rs if x["stage"] == "geometry") == 1:
            # RADV merges the vertex shader into the geometry stage (one NGG program).
            r["dxil_hash"] = shaders["vertex"]
            r["shader_stage"] = "vertex"
            r["attrib"] = "merged VS+GS: the translated vertex shader and the geometry stage the translator adds for rectangle lists, one program in RADV"
        elif r["dxil_hash"] and sum(1 for x in rs if x["stage"] == r["stage"]) == 1:
            r["shader_stage"] = r["stage"]
        else:
            r["shader_stage"] = ""
            r["attrib"] = "NOT ATTRIBUTED: " + r["note"]
        r["partners"] = {st: h for st, h in shaders.items()}
        a = asm.get((r["index"], r["radv_name"], r["Hash"]))
        r["asm"] = a if a and a["listing_matches"] == "1" else None
        meas.append(r)

unattributed = [m for m in meas if not m["shader_stage"]]
by_shader = collections.defaultdict(list)
for m in meas:
    if m["shader_stage"]:
        by_shader[m["dxil_hash"]].append(m)


def pick(ms, prefer=None):
    """The pipeline that stands for a shader: one drawn in the last Series S run (first-use-s.txt),
    else one drawn in the last Series X run, else the lowest number in the catalogue. Nothing measured decides."""
    if prefer:
        p = [m for m in ms if m["index"] in prefer]
        if p:
            ms = p
    return sorted(ms, key=lambda m: (-int(m["first_use_s"]), -int(m["first_use_x"]), -int(m["early"]), int(m["index"])))[0]


def num(x):
    try:
        return int(x)
    except (TypeError, ValueError):
        return None


rows = []
rep_index = {}


def row(h, role, fam, events, partner_of, m, ms):
    c = census.get(h, {})
    t = T.get(h)
    cons = num(t["console_instr"]) if t else num(c.get("c_total"))
    fin = num(m["Instructions"])
    instrs = [num(x["Instructions"]) for x in ms]
    r = collections.OrderedDict()
    r["dxil_hash"] = h
    r["stage"] = m["shader_stage"]
    r["name"] = t["name"] if t else c.get("name", "")
    r["family"] = fam
    r["role"] = role
    r["partner_of"] = partner_of
    r["events_in_frame"] = events
    r["console_instr"] = cons if cons is not None else ""
    r["ir_total"] = (t["ir_total"] if t else c.get("total", ""))
    r["final_instr"] = fin
    r["final_code_size"] = m["Code size"]
    r["ratio_final_console"] = f"{fin / cons:.3f}" if cons else ""
    a = m["asm"]
    for op in ASM_OPS:
        r["final_" + op] = a.get(op, "0") if a else ""
    delay = num(a.get("s_delay_alu", "0")) if a else None
    r["final_instr_wo_delay_alu"] = fin - delay if delay is not None else ""
    r["ratio_wo_delay_alu_console"] = f"{(fin - delay) / cons:.3f}" if (cons and delay is not None) else ""
    for k in STATS:
        if k not in ("Instructions", "Code size"):
            r[COL[k]] = m[k]
    r["final_valu_ops"] = num(m["VALU"]) + num(m["VOPD"])
    for k in C_KEYS[1:9]:
        r["console_" + k[2:]] = c.get(k, "")
    r["console_wave64"] = c.get("wave64", "")
    r["noop_fs"] = int(m["shader_stage"] == "pixel" and m["Instructions"] == "1")
    r["radv_name"] = m["radv_name"]
    r["pipeline_index"] = m["index"]
    r["pipeline_key"] = m["key"]
    r["pipeline_shaders"] = m["pipeline_shaders"]
    r["pipelines_measured"] = len(ms)
    r["final_instr_min"] = min(instrs)
    r["final_instr_median"] = int(statistics.median(instrs))
    r["final_instr_max"] = max(instrs)
    r["same_name_as_real_cache"] = m["same_name_as_real_cache"]
    r["code_in_real_cache"] = m["code_in_real_cache"]
    r["note"] = m["attrib"]
    return r


missing = []
for t in targets:
    h = t["dxil_hash"]
    ms = by_shader.get(h, [])
    if not ms:
        missing.append(t)
        continue
    m = pick(ms)
    rep_index[h] = m["index"]
    rows.append(row(h, "target", t["family"], t["events_in_frame"], "", m, ms))

# pixel partners: every pixel shader measured beside a target
ps = collections.defaultdict(list)
for m in meas:
    if m["shader_stage"] == "pixel" and m["dxil_hash"] not in T:
        ps[m["dxil_hash"]].append(m)
reps = set(rep_index.values())
for h, ms in ps.items():
    m = pick(ms, reps)
    with_t = collections.Counter()
    for x in ms:
        for st, th in x["partners"].items():
            if th in T:
                with_t[th] += 1
    tl = sorted(with_t, key=lambda th: -int(T[th]["events_in_frame"]))
    fam = T[tl[0]]["family"] if tl else ""
    r = row(h, "pixel_partner", fam, "", " ".join(tl), m, ms)
    r["in_representative_pipeline"] = int(m["index"] in reps)
    rows.append(r)
for r in rows:
    r.setdefault("in_representative_pipeline", "")

cols = list(rows[0].keys())
with open(f"{OUT}/results.tsv", "w", newline="") as f:
    w = csv.DictWriter(f, cols, delimiter="\t", lineterminator="\n")
    w.writeheader()
    w.writerows(rows)

# variants.tsv: every measurement
with open(f"{OUT}/variants.tsv", "w", newline="") as f:
    vc = ["dxil_hash", "shader_stage", "role", "name", "index", "key", "early", "first_use_s", "first_use_x", "state",
          "pipeline_shaders", "radv_name", "made_ms", "same_name_as_real_cache", "code_in_real_cache"] + STATS + ASM_OPS + ["attrib"]
    w = csv.DictWriter(f, vc, delimiter="\t", lineterminator="\n", extrasaction="ignore")
    w.writeheader()
    for m in sorted(meas, key=lambda m: (m["dxil_hash"], int(m["index"]))):
        d = dict(m)
        h = m["dxil_hash"]
        d["role"] = "target" if h in T else ("pixel_partner" if m["shader_stage"] == "pixel" else "")
        d["name"] = T[h]["name"] if h in T else census.get(h, {}).get("name", "")
        for op in ASM_OPS:
            d[op] = m["asm"].get(op, "0") if m["asm"] else ""
        w.writerow(d)

# ---- tables ----
md = []


def table(title, groups, weighted):
    md.append(f"\n### {title}\n")
    head = ["grupo", "shaders", "Σ console_instr", "Σ final_instr", "final/consola", "Σ final sin s_delay_alu", "sin s_delay_alu/consola", "Σ code size (bytes)"]
    if weighted:
        head += ["final/consola ponderada por eventos", "ídem sin s_delay_alu"]
    md.append("| " + " | ".join(head) + " |")
    md.append("|" + "|".join(["---"] + ["---:"] * (len(head) - 1)) + "|")
    for g, rs in groups:
        rs = [r for r in rs if r["console_instr"] != ""]
        if not rs:
            continue
        sc = sum(r["console_instr"] for r in rs)
        sf = sum(r["final_instr"] for r in rs)
        hasd = all(r["final_instr_wo_delay_alu"] != "" for r in rs)
        sd = sum(r["final_instr_wo_delay_alu"] for r in rs) if hasd else None
        line = [g, str(len(rs)), f"{sc:,}", f"{sf:,}", f"{sf / sc:.2f}", f"{sd:,}" if hasd else "", f"{sd / sc:.2f}" if hasd else "",
                f"{sum(int(r['final_code_size']) for r in rs):,}"]
        if weighted:
            wc = sum(int(r["events_in_frame"]) * r["console_instr"] for r in rs)
            wf = sum(int(r["events_in_frame"]) * r["final_instr"] for r in rs)
            line.append(f"{wf / wc:.2f}")
            line.append(f"{sum(int(r['events_in_frame']) * r['final_instr_wo_delay_alu'] for r in rs) / wc:.2f}" if hasd else "")
        md.append("| " + " | ".join(line) + " |")


tg = [r for r in rows if r["role"] == "target"]
fams = sorted({r["family"] for r in tg}, key=lambda f: -sum(int(r["events_in_frame"]) for r in tg if r["family"] == f))
OUTLIER = "b538852f58c99307"
table("Shaders objetivo por familia", [(f, [r for r in tg if r["family"] == f]) for f in fams] + [("**todos**", tg)]
      + [("indirect_light sin `b538852f58c99307`", [r for r in tg if r["family"] == "indirect_light" and r["dxil_hash"] != OUTLIER]),
         ("todos sin `b538852f58c99307`", [r for r in tg if r["dxil_hash"] != OUTLIER]),
         ("todos sin rt_vbuffer ni `b538852f58c99307`", [r for r in tg if r["dxil_hash"] != OUTLIER and r["family"] != "rt_vbuffer"])], True)
import statistics as st
md.append("")
md.append("Razón final/consola por shader objetivo (sin sumar): mediana %.2f, media geométrica %.2f, mínimo %.2f, máximo %.2f; cuartiles %.2f y %.2f." % (
    st.median(float(r["ratio_final_console"]) for r in tg), st.geometric_mean(float(r["ratio_final_console"]) for r in tg),
    min(float(r["ratio_final_console"]) for r in tg), max(float(r["ratio_final_console"]) for r in tg),
    *[st.quantiles([float(r["ratio_final_console"]) for r in tg], n=4)[i] for i in (0, 2)]))
table("Shaders objetivo por etapa", [(s, [r for r in tg if r["stage"] == s]) for s in ("mesh", "vertex", "compute")], True)
pp = [r for r in rows if r["role"] == "pixel_partner" and not r["noop_fs"]]
pfam = sorted({r["family"] for r in pp})
table("Pixel shaders acompañantes (sin los que RADV deja en `s_endpgm`), por familia del objetivo que acompañan",
      [(f, [r for r in pp if r["family"] == f]) for f in pfam] + [("**todos**", pp)], False)
md.append("")
md.append("Razón por pixel shader (sin sumar): mediana %.2f, media geométrica %.2f, mínimo %.2f, máximo %.2f." % (
    st.median(float(r["ratio_final_console"]) for r in pp), st.geometric_mean(float(r["ratio_final_console"]) for r in pp),
    min(float(r["ratio_final_console"]) for r in pp), max(float(r["ratio_final_console"]) for r in pp)))
table("Pixel shaders acompañantes: solo los del pipeline representativo de cada objetivo",
      [(f, [r for r in pp if r["family"] == f and r["in_representative_pipeline"] == 1]) for f in pfam]
      + [("**todos**", [r for r in pp if r["in_representative_pipeline"] == 1])], False)


def listing(title, rs):
    md.append(f"\n### {title}\n")
    md.append("| dxil_hash | etapa | nombre | familia | eventos | console_instr | ir_total | final_instr | code size | s_delay_alu | final/consola | sin s_delay_alu/consola |")
    md.append("|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    for r in rs:
        md.append(f"| `{r['dxil_hash']}` | {r['stage']} | {r['name']} | {r['family']} | {r['events_in_frame']} | {r['console_instr']} | {r['ir_total']} | {r['final_instr']} | {r['final_code_size']} | {r['final_s_delay_alu']} | {r['ratio_final_console']} | {r['ratio_wo_delay_alu_console']} |")


srt = sorted(tg, key=lambda r: -float(r["ratio_final_console"]))
listing("Los 10 objetivos con mayor razón", srt[:10])
listing("Los 10 objetivos con menor razón", srt[-10:][::-1])
listing("Todos los objetivos", sorted(tg, key=lambda r: -int(r["events_in_frame"])))
psr = sorted([r for r in rows if r["role"] == "pixel_partner"], key=lambda r: -float(r["ratio_final_console"]))
listing("Pixel shaders acompañantes: los 10 con mayor razón", psr[:10])
listing("Pixel shaders acompañantes: los 10 con menor razón", psr[-10:][::-1])

# composition of the final code
md.append("\n### Composición del código final (suma sobre los shaders objetivo, por familia)\n")
md.append("| familia | final_instr | VALU | VOPD | SALU | VMEM | SMEM | Branches | Copies | s_delay_alu | s_waitcnt* | s_clause | s_nop | consola: total | valu | sop | smem | buffer+image | sopp |")
md.append("|---|" + "---:|" * 18)
for f in fams + ["**todos**"]:
    rs = tg if f == "**todos**" else [r for r in tg if r["family"] == f]
    s = lambda k: sum(int(r[k] or 0) for r in rs)
    md.append(f"| {f} | {s('final_instr'):,} | {s('final_valu'):,} | {s('final_vopd'):,} | {s('final_salu'):,} | {s('final_vmem'):,} | {s('final_smem'):,} | {s('final_branches'):,} | {s('final_copies'):,} | {s('final_s_delay_alu'):,} | {s('final_s_waitcnt') + s('final_s_waitcnt_depctr') + s('final_s_wait_event'):,} | {s('final_s_clause'):,} | {s('final_s_nop'):,} | {s('console_instr'):,} | {s('console_valu'):,} | {s('console_sop'):,} | {s('console_smem'):,} | {s('console_buffer') + s('console_image'):,} | {s('console_sopp'):,} |")

# most frequent instructions of the final code
tot = collections.Counter()
meta = {"index", "key", "radv_name", "Hash", "stats_instructions", "listed", "listing_matches"}
for r in tg:
    a = asm.get((r["pipeline_index"], r["radv_name"], r["final_hash"]))
    if a:
        tot.update({k: int(v) for k, v in a.items() if k not in meta})
allc = sum(tot.values())
md.append("\n### Las 25 instrucciones más frecuentes del código final (suma sobre los 73 objetivos, del listado de ACO)\n")
md.append("| instrucción | veces | % |")
md.append("|---|---:|---:|")
for k, v in tot.most_common(25):
    md.append(f"| `{k}` | {v:,} | {100 * v / allc:.1f} |")
md.append(f"| (total listado) | {allc:,} | 100 |")

# spread across pipelines
md.append("\n### Objetivos medidos en más de un pipeline: cuánto cambia `final_instr` según el pipeline\n")
md.append("| dxil_hash | nombre | pipelines | elegido | mín | mediana | máx |")
md.append("|---|---|---:|---:|---:|---:|---:|")
for r in sorted(tg, key=lambda r: -int(r["events_in_frame"])):
    if r["pipelines_measured"] > 1:
        md.append(f"| `{r['dxil_hash']}` | {r['name']} | {r['pipelines_measured']} | {r['final_instr']} | {r['final_instr_min']} | {r['final_instr_median']} | {r['final_instr_max']} |")

open(f"{I}/tables.md", "w").write("\n".join(md) + "\n")
print("targets measured:", len(tg), "of", len(targets), "| missing:", [t["dxil_hash"] for t in missing])
print("pixel partners:", sum(1 for r in rows if r["role"] == "pixel_partner"), "| noop:", sum(r["noop_fs"] for r in rows))
print("unattributed blocks:", len(unattributed))
print("checks: same name", collections.Counter(r["same_name_as_real_cache"] for r in rows), "code", collections.Counter(r["code_in_real_cache"] for r in rows))
print("asm coverage:", sum(1 for r in rows if r["final_s_delay_alu"] != ""), "of", len(rows))
for t in targets:
    c = census.get(t["dxil_hash"], {})
    if c.get("c_total") != t["console_instr"] or c.get("total") != t["ir_total"]:
        print("census differs for", t["dxil_hash"], c.get("c_total"), t["console_instr"], c.get("total"), t["ir_total"])
