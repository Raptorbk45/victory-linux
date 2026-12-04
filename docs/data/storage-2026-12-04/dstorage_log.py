#!/usr/bin/env python3
"""Resume por segundo un VICTORY_DSTORAGE_LOG (crates/victory-hle/src/modules/dstorage.rs, `stream_log`).

uso: dstorage_log.py <archivo> [desde HH:MM:SS] [hasta HH:MM:SS]    (hora UTC, la del log del juego)

Columnas (por el segundo en que cada pedido termino):
  req      pedidos terminados;  dst_mb / src_mb: MB escritos al destino / leidos de la fuente
  wait     ms entre el Submit del titulo y que un worker tomo el pedido (media/max): la cola del pool
  run      ms de un worker en el pedido: leer + zlib/BCPack + escribir el destino (media/max)
  workers  workers ocupados en promedio (suma de run / 1000 ms; el pool tiene 8)
  fail     pedidos con error
  seen     ms entre que se escribio un status y que el titulo lo miro (media/max, y cuantos)
  maps     llamadas de mapeo del titulo en ese segundo: llamadas, paginas, ms en total, ms la mas
           larga, ms esperando el lock
Al final: totales del rango y los archivos con mas MB de destino.
"""
import collections
import sys
import time


def stamp(sec):
    return time.strftime('%H:%M:%S', time.gmtime(sec))


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    lo = sys.argv[2] if len(sys.argv) > 2 else '00:00:00'
    hi = sys.argv[3] if len(sys.argv) > 3 else '99:99:99'
    files, secs, by_file = {}, {}, collections.Counter()

    def row(ms):
        return secs.setdefault(ms // 1000, dict(n=0, dst=0, src=0, wait=0, wmax=0, run=0, rmax=0,
                                                fail=0, seen=0, seen_n=0, smax=0, maps=None))

    for line in open(sys.argv[1], errors='replace'):
        p = line.rstrip('\r\n').split('\t')
        try:
            if p[0] == 'F':
                files[p[1]] = p[2].replace('\\', '/').rsplit('/', 1)[-1]
            elif p[0] == 'R':
                src, dst, options = int(p[5]), int(p[6]), int(p[7], 16)
                submitted, started, done = int(p[9]), int(p[10]), int(p[11])
                r = row(done)
                wait, run = max(0, started - submitted), max(0, done - started)
                r['n'] += 1
                r['dst'] += dst
                r['src'] += src
                r['wait'] += wait
                r['wmax'] = max(r['wmax'], wait)
                r['run'] += run
                r['rmax'] = max(r['rmax'], run)
                r['fail'] += p[12] != '0'
                if lo <= stamp(done // 1000) < hi:
                    by_file['(memoria)' if options & (1 << 22) else p[3]] += dst
            elif p[0] == 'P':
                written, seen = int(p[2]), int(p[3])
                r = row(seen)
                late = max(0, seen - written)
                r['seen'] += late
                r['seen_n'] += 1
                r['smax'] = max(r['smax'], late)
            elif p[0] == 'M':
                row(int(p[1]))['maps'] = [int(x) for x in p[2:7]]
        except (IndexError, ValueError):
            continue
    print('%-8s %5s %8s %8s %11s %11s %7s %4s %15s  %s' % (
        'utc', 'req', 'dst_mb', 'src_mb', 'wait ms', 'run ms', 'workers', 'fail', 'seen ms (n)',
        'maps: calls pages ms longest lock_ms'))
    tot = collections.Counter()
    for sec in sorted(secs):
        t = stamp(sec)
        if not (lo <= t < hi):
            continue
        r = secs[sec]
        n, sn = max(r['n'], 1), max(r['seen_n'], 1)
        print('%-8s %5d %8.1f %8.1f %5.1f/%-5d %5.1f/%-5d %7.2f %4d %5.1f/%-5d(%3d)  %s' % (
            t, r['n'], r['dst'] / 1e6, r['src'] / 1e6, r['wait'] / n, r['wmax'], r['run'] / n, r['rmax'],
            r['run'] / 1000, r['fail'], r['seen'] / sn, r['smax'], r['seen_n'],
            ' '.join(map(str, r['maps'])) if r['maps'] else '-'))
        for k in ('n', 'dst', 'src', 'wait', 'run', 'fail'):
            tot[k] += r[k]
        tot['secs'] += 1
    n = max(tot['n'], 1)
    print('total: %d s, %d pedidos, %.1f MB destino, %.1f MB fuente, wait medio %.1f ms, run medio %.1f ms, '
          'workers medios %.2f, %d fallos' % (
              tot['secs'], tot['n'], tot['dst'] / 1e6, tot['src'] / 1e6, tot['wait'] / n, tot['run'] / n,
              tot['run'] / 1000 / max(tot['secs'], 1), tot['fail']))
    for source, size in by_file.most_common(8):
        print('  %8.1f MB  %s' % (size / 1e6, files.get(source, source)))


if __name__ == '__main__':
    main()
