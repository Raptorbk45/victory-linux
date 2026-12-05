#!/usr/bin/env python3
"""Instantes de bajón alineados entre corridas.

uso: moments.py <log> [<log> ...]          (cada log: salida de ./run.sh con VICTORY_QUEUE_STATS=1)

Cómo alinea:
  - Segmentos de escena: tramos de segundos con draws >= 800, separados por pantallas de carga o
    cortes (segundos con draws < 200). La cinemática va por reloj, así que dentro de un segmento el
    "segundo desde que empezó" es comparable entre corridas.
  - Episodio: "xNs" segundos de bajón seguidos, "min_fps" el peor; las demás columnas son de su
    primer segundo.
  - Bajón: un segundo con (fps < 25 y los 3 anteriores a >= 35 fps), o texture_mb >= 10, o
    worst_ms >= 100. Los segundos de bajón seguidos forman un episodio; cuenta su primer segundo.
  - Los episodios de todas las corridas se agrupan por (segmento, segundo) con tolerancia de 2 s.
    Cada fila es un instante; cada columna, una corrida (la más cercana en ese grupo, o "-").

Por instante y corrida imprime: fps, worst_ms, draws, texture_mb, index_pass inline_ms y, si el log
las tiene (stats: ahead_work, ahead_work_of): MB subidos por la pasada, MB sin uso visto nunca,
slots re-mapeados sin uso visto, páginas de CopyPageMappings, MB de DirectStorage, y de los MB
subidos en ese segundo qué parte se usó en <= 10 frames, > 100 frames, se re-subió antes de usarse
o nunca (ventana 1000 frames), más los 3 pedidos de DirectStorage más grandes.
"""
import calendar
import re
import sys

ANSI = re.compile(r'\x1b\[[0-9;]*m')
KV = re.compile(r'(\w+)=("[^"]*"|[^\s]+)')


def kv(text):
    out = {}
    for k, v in KV.findall(text):
        v = v.strip('"')
        try:
            out[k] = float(v)
        except ValueError:
            out[k] = v
    return out


def epoch(stamp):
    return calendar.timegm(time_tuple(stamp))


def time_tuple(stamp):
    d, t = stamp.split('T')
    y, mo, da = map(int, d.split('-'))
    h, mi, s = map(int, t.split(':'))
    return (y, mo, da, h, mi, s, 0, 0, 0)


def read(path):
    sec, extra, origins = [], {}, {}
    for raw in open(path, errors='replace'):
        s = ANSI.sub('', raw)
        m = re.match(r'(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)', s)
        if not m:
            continue
        t = epoch(m[1])
        if 'stats: second ' in s:
            sec.append((t, kv(s.split('stats: second', 1)[1])))
        elif 'stats: lane_stood ' in s:
            extra.setdefault(t, {})['stood'] = kv(s.split('lane_stood', 1)[1].split('top=')[0]).get('pass_ms')
        elif 'stats: defer_views ' in s:
            extra.setdefault(t, {})['defer'] = kv(s.split('defer_views', 1)[1])
        elif 'stats: index_pass ' in s:
            extra.setdefault(t, {})['inline_ms'] = kv(s.split('index_pass', 1)[1]).get('inline_ms')
        elif 'stats: ahead_work_of ' in s:
            d = kv(s.split('ahead_work_of', 1)[1])
            origins[int(d.get('origin', 0))] = d
        elif 'stats: ahead_work ' in s:
            extra.setdefault(t, {})['now'] = kv(s.split('ahead_work', 1)[1])
    # A second's line closes (t - 1, t]: its uploads began at t - 1 or t.
    seconds = {t for t, _ in sec}
    for o, d in origins.items():
        extra.setdefault(o + 1 if o + 1 in seconds else o, {})['of'] = d
    return sec, extra


def near(extra, t, key):
    for dt in (0, -1, 1):
        v = extra.get(t + dt, {}).get(key)
        if v is not None:
            return v
    return None


def episodes(sec):
    """(segment, offset, t, values) of each drop's first second."""
    out, seg, start, prev_drop = [], -1, None, False
    history = []
    for t, v in sec:
        draws, fps = v.get('draws', 0), v.get('fps', 0)
        if draws < 200:
            start, prev_drop, history = None, False, []
            continue
        if draws < 800:
            continue
        if start is None:
            seg += 1
            start = t
        calm = len(history) >= 3 and all(f >= 35 for f in history[-3:])
        drop = (fps < 25 and calm) or v.get('texture_mb', 0) >= 10 or v.get('worst_ms', 0) >= 100
        if drop and not prev_drop:
            out.append((seg, t - start, t, dict(v, span=1, low=fps)))
        elif drop and out:
            out[-1][3]['span'] += 1
            out[-1][3]['low'] = min(out[-1][3]['low'], fps)
        prev_drop = drop
        history.append(fps)
    return out


def classes(sec):
    """Seconds of drops and calm seconds (fps >= 35, worst < 60), in scenes."""
    drop, calm, history = set(), set(), []
    for t, v in sec:
        if v.get('draws', 0) < 800:
            history = []
            continue
        fps = v.get('fps', 0)
        quiet = len(history) >= 3 and all(f >= 35 for f in history[-3:])
        if (fps < 25 and quiet) or v.get('texture_mb', 0) >= 10 or v.get('worst_ms', 0) >= 100 or fps < 25:
            drop.add(t)
        elif fps >= 35 and v.get('worst_ms', 0) < 60:
            calm.add(t)
        history.append(fps)
    return drop, calm


def control(sec, extra):
    drop, calm = classes(sec)
    names = ('d0', 'd1_10', 'd11_100', 'd100p', 'again', 'never')
    lines = []
    for label, group in (('bajones', drop), ('tranquilos', calm)):
        tot = dict.fromkeys(names, 0.0)
        whys = {w: [0.0, 0.0] for w in ('view', 'content', 'remapped', 'relook', 'other')}
        title = [0.0, 0.0]
        up = 0.0
        n = 0
        for t in group:
            of = extra.get(t, {}).get('of')
            if not of:
                continue
            n += 1
            up += of.get('up_mb', 0)
            for k in names:
                tot[k] += of.get(f'{k}_mb', 0)
            for w in whys:
                whys[w][0] += of.get(f'why_{w}_mb', 0)
                whys[w][1] += of.get(f'why_{w}_never_mb', 0)
            title[0] += of.get('title_heap_mb', 0)
            title[1] += of.get('title_heap_never_mb', 0)
        if up:
            parts = ' '.join(f"{k}={tot[k] / up:.0%}" for k in names)
            lines.append(f"   {label:<11} segundos={n} subidos={up:.0f}MB  {parts}")
            if any(u for u, _ in whys.values()):
                lines.append('               never por motivo (never/subido): ' + ' '.join(
                    f"{w}={nv:.0f}/{u:.0f}MB({nv / u:.0%})" for w, (u, nv) in whys.items() if u)
                    + f"  pasada sobre heaps del título: {title[1]:.0f}/{title[0]:.0f}MB")
    return lines


def cell(ep, extra):
    if ep is None:
        return None
    _, off, t, v = ep
    row = dict(off=off, span=v.get('span', 1), low=v.get('low', 0), fps=v.get('fps'), worst=v.get('worst_ms'), draws=v.get('draws'),
               tex=v.get('texture_mb'), inline=near(extra, t, 'inline_ms'),
               stood=near(extra, t, 'stood'), defer=near(extra, t, 'defer'))
    now = near(extra, t, 'now')
    if now:
        row.update(up=now.get('up_mb'), unseen=now.get('up_unseen_mb'), runseen=now.get('remap_unseen'),
                   rtab=now.get('remap_tabled'), pages=now.get('copy_pages'), ds=now.get('ds_mb'),
                   top=now.get('ds_top'), card=now.get('card_uses'))
    of = extra.get(t, {}).get('of')
    if of and of.get('up_mb'):
        total = of['up_mb']
        frac = lambda *ks: sum(of.get(f'{k}_mb', 0) for k in ks) / total
        row.update(u10=frac('d0', 'd1_10'), u100p=frac('d100p'), again=frac('again'), never=frac('never'))
        if 'why_view_mb' in of:
            row['whys'] = {w: (of.get(f'why_{w}_mb', 0), of.get(f'why_{w}_never_mb', 0)) for w in ('view', 'content', 'remapped', 'relook', 'other')}
            row['title'] = (of.get('title_heap_mb', 0), of.get('title_heap_never_mb', 0))
    return row


def fmt(r):
    if r is None:
        return '-'
    s = f"+{r['off']:>3}s x{r['span']}s min_fps={r['low']:.0f} fps={r['fps']:.0f} worst={r['worst']:.0f} draws={r['draws']:.0f} tex={r['tex']:.1f}"
    if r.get('inline') is not None:
        s += f" pass={r['inline']:.0f}ms"
    if r.get('stood') is not None:
        s += f" lane_pass={r['stood']:.0f}ms"
    if r.get('defer'):
        d = r['defer']
        s += (f" | defer: deferred={d.get('deferred_mb', 0):.0f}MB uploaded={d.get('uploaded_mb', 0):.0f}MB"
              f" waiting={d.get('waiting', 0):.0f} aged={d.get('aged', 0):.0f} use={d.get('promoted_use', 0):.0f}"
              f" map={d.get('promoted_map', 0):.0f} seen={d.get('seen_before_ready', 0):.0f}")
    if 'up' in r:
        s += (f" | up={r['up']:.1f}MB unseen={r['unseen']:.1f}MB remap_unseen={r['runseen']:.0f}"
              f" remap_tabled={r['rtab']:.0f} pages={r['pages']:.0f} ds={r['ds']:.1f}MB")
        if r.get('card') is not None:
            s += f" card_uses={r['card']:.0f}"
    if 'never' in r:
        s += f" | <=10f={r['u10']:.0%} >100f={r['u100p']:.0%} again={r['again']:.0%} never={r['never']:.0%}"
    if r.get('whys'):
        s += ' | never por motivo: ' + ' '.join(
            f"{w}={n:.0f}/{u:.0f}MB" for w, (u, n) in r['whys'].items() if u)
        s += f" title_heap={r['title'][1]:.0f}/{r['title'][0]:.0f}MB"
    if r.get('top'):
        s += f" | top={r['top']}"
    return s


def main():
    paths = sys.argv[1:]
    if not paths:
        sys.exit(__doc__)
    runs = []
    summaries = []
    for p in paths:
        sec, extra = read(p)
        runs.append((p.rsplit('/', 1)[-1], episodes(sec), extra))
        summaries.append((p.rsplit('/', 1)[-1], control(sec, extra)))
    keys = sorted({(e[0], e[1]) for _, eps, _ in runs for e in eps})
    groups = []
    for seg, off in keys:
        if groups and groups[-1][0] == seg and off - groups[-1][1][-1] <= 2:
            groups[-1][1].append(off)
        else:
            groups.append((seg, [off]))
    print('corridas:', ', '.join(name for name, _, _ in runs))
    for n, (seg, offs) in enumerate(groups, 1):
        lo, hi = min(offs), max(offs)
        present = []
        for name, eps, extra in runs:
            hit = [e for e in eps if e[0] == seg and lo <= e[1] <= hi]
            present.append((name, cell(hit[0] if hit else None, extra)))
        k = sum(r is not None for _, r in present)
        print(f"\n#{n} segmento {seg} +{lo}..{hi}s  (en {k} de {len(runs)} corridas)")
        for name, r in present:
            print(f"   {name:<28} {fmt(r)}")
    print("\nControl: MB que subió la pasada, por distancia hasta el próximo uso visto (ahead_work_of)")
    for name, lines in summaries:
        print(f" {name}:" if lines else f" {name}: sin líneas ahead_work_of")
        for line in lines:
            print(line)


if __name__ == '__main__':
    main()
