import re,sys,datetime as dt
A=re.compile(r'\x1b\[[0-9;]*m')
sec={};um={};lane={}
def kv(s): return {k:float(v) for k,v in re.findall(r'(\w+)=([\d.]+)',s)}
for raw in open(sys.argv[1],errors='replace'):
    s=A.sub('',raw)
    if 'um_stats utc=' in s:
        d=kv(s[s.index('um_stats'):]); t=int(d['utc']); um[t]=d; continue
    m=re.match(r'(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)',s)
    if not m: continue
    t=int(dt.datetime.fromisoformat(m[1]).replace(tzinfo=dt.timezone.utc).timestamp())
    if 'stats: second' in s: sec[t]=kv(s.split('stats: second')[1])
    elif 'lane_stood' in s:
        d=kv(s); d['top']=s.split('top=')[1].strip()[:90]; lane[t]=d
rows=[]
for t in sorted(sec):
    d=sec[t]
    if d.get('draws',0)<800: continue
    u=um.get(t) or um.get(t-1) or {}; l=lane.get(t,{})
    rows.append((t,d,u,l))
print("hora      fps  worst draws texMB prep | subm/s submit flush va_ops va_ms va_mb ioctl ioctlmax submax | lane fence val lists")
for t,d,u,l in rows:
    print(f"{dt.datetime.utcfromtimestamp(t):%H:%M:%S} {d['fps']:5.1f} {d.get('worst_ms',0):5.0f} {d['draws']:5.0f} {d.get('texture_mb',0):5.1f} {d.get('preparing_ms',0):5.1f} | {u.get('submits',0):5.0f} {u.get('submit_ms',0):6.1f} {u.get('flush_ms',0):5.1f} {u.get('va_ops',0):6.0f} {u.get('va_ms',0):5.1f} {u.get('va_mb',0):6.1f} {u.get('ioctl_ms',0):6.1f} {u.get('ioctl_max_ms',0):5.1f} {u.get('submit_max_ms',0):5.1f} | {l.get('fence_ms',0):5.2f} {l.get('value_ms',0):5.2f} {l.get('lists_ms',0):5.2f} {l.get('top','')[:60]}")
import statistics as st
slow=[r for r in rows if r[1]['fps']<20]; fast=[r for r in rows if r[1]['fps']>=30]
for name,g in (('lentos <20',slow),('rapidos >=30',fast)):
    if not g: continue
    f=lambda k,i: st.mean(r[i].get(k,0) for r in g)
    print(f"\n{name} n={len(g)} fps={f('fps',1):.1f} draws={f('draws',1):.0f} texMB={f('texture_mb',1):.1f} prep={f('preparing_ms',1):.1f} | submit_ms/s={f('submit_ms',2):.1f} flush={f('flush_ms',2):.1f} va_ops={f('va_ops',2):.0f} va_ms={f('va_ms',2):.1f} va_mb={f('va_mb',2):.1f} ioctl={f('ioctl_ms',2):.1f} lock={f('lock_ms',2):.2f} | lane fence={f('fence_ms',3):.2f} value={f('value_ms',3):.2f} lists={f('lists_ms',3):.2f}")
