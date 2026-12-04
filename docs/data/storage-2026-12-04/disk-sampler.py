#!/usr/bin/env python3
# Waits for the game (victory.exe run), then each second writes: UTC time, sda read MB/s,
# read IOs/s, avg read latency ms, util %, total CPU %, and the 6 busiest threads of the game (comm:%).
import os, time, glob, sys
out = open(sys.argv[1], 'w', buffering=1)
def game():
    for p in glob.glob('/proc/[0-9]*/cmdline'):
        try:
            c = open(p, 'rb').read().replace(b'\0', b' ')
        except Exception: continue
        if b'victory.exe' in c and b' run ' in c: return p.split('/')[2]
    return None
def disk():
    for l in open('/proc/diskstats'):
        f = l.split()
        if f[2] == 'sda': return int(f[3]), int(f[5]), int(f[6]), int(f[12])  # reads, sectors, ms reading, io_ticks
def cpu():
    f = open('/proc/stat').readline().split()[1:]; v = list(map(int, f)); return sum(v), v[3] + v[4]
def threads(pid):
    r = {}
    for t in glob.glob(f'/proc/{pid}/task/*'):
        try:
            s = open(t + '/stat').read(); comm = s[s.index('(')+1:s.rindex(')')]; rest = s[s.rindex(')')+2:].split()
            r[t.rsplit('/',1)[1]] = (comm, int(rest[11]) + int(rest[12]))
        except Exception: pass
    return r
pid = None
while pid is None:
    pid = game(); time.sleep(2)
out.write(f'# game pid {pid}\n# utc\tread_MBs\tread_iops\tread_lat_ms\tutil_pct\tcpu_pct\ttop_threads\n')
hz = os.sysconf('SC_CLK_TCK')
d0, c0, t0 = disk(), cpu(), threads(pid)
while os.path.exists(f'/proc/{pid}'):
    time.sleep(1)
    d1, c1, t1 = disk(), cpu(), threads(pid)
    reads = d1[0]-d0[0]; mb = (d1[1]-d0[1])*512/1e6; lat = (d1[2]-d0[2])/reads if reads else 0; util = (d1[3]-d0[3])/10
    tot = c1[0]-c0[0]; cpu_pct = 100*(1-(c1[1]-c0[1])/tot) if tot else 0
    busy = sorted(((t1[k][1]-t0[k][1])*100/hz, t1[k][0]) for k in t1 if k in t0)[-6:][::-1]
    out.write(time.strftime('%H:%M:%S', time.gmtime()) + f'\t{mb:.1f}\t{reads}\t{lat:.1f}\t{util:.0f}\t{cpu_pct:.0f}\t' + ' '.join(f'{n}:{p:.0f}' for p, n in busy) + '\n')
    d0, c0, t0 = d1, c1, t1
