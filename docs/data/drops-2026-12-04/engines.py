import re,datetime as dt,collections,numpy as np
A=re.compile(r'\x1b\[[0-9;]*m')
# GPU engines from sampler
g=collections.defaultdict(dict)  # t_ns -> fd -> dict
for l in open(__import__('sys').argv[2]):
    if not l.startswith('G '): continue
    _,t,rest=l.rstrip().split(' ',2); fd,*kv=rest.split('|')
    d={}
    for x in kv:
        k,v=x.split(':',1); m=re.match(r'(\d+)',v); d[k]=int(m[1]) if m else 0
    g[int(t)][fd]=d
ts=sorted(g); eng={}
for a,b in zip(ts,ts[1:]):
    dtt=(b-a)/1e9; s={}
    for k in ('drm-engine-gfx','drm-engine-compute'):
        s[k]=sum(g[b][f].get(k,0)-g[a].get(f,{}).get(k,0) for f in g[b] if f in g[a])/1e6/dtt  # ms per s
    s['vram']=sum(g[b][f].get('drm-memory-vram',0) for f in g[b])/1024
    s['gtt']=sum(g[b][f].get('drm-memory-gtt',0) for f in g[b])/1024
    s['evict']=sum(g[b][f].get('amd-evicted-vram',0) for f in g[b])/1024
    eng[int(b/1e9)]=s
sec={};lane={};led={};clk={}
def kv(s): return {k:float(v) for k,v in re.findall(r'(\w+)=([\d.]+)',s)}
for raw in open(__import__('sys').argv[1],errors='replace'):
    s=A.sub('',raw); m=re.match(r'(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)',s)
    if not m: continue
    t=int(dt.datetime.fromisoformat(m[1]).replace(tzinfo=dt.timezone.utc).timestamp())
    if 'stats: second' in s: sec[t]=kv(s.split('stats: second')[1])
    elif 'lane_stood' in s: lane[t]=kv(s.split('lane_stood')[1].split('top=')[0])
    elif 'refresh stages per frame' in s:
        m2=re.search(r'([\d.]+) refreshes ([\d.]+) ms',s); led[t]=float(m2[2]) if m2 else 0
    elif 'stats: clock' in s: clk[t]=kv(s.split('stats: clock')[1])
rows=[]
for t in sorted(sec):
    d=sec[t]
    if d.get('draws',0)<800 or d.get('fps',0)<=0: continue
    e=eng.get(t) or eng.get(t+1) or eng.get(t-1)
    if not e: continue
    f=d['fps']; l=lane.get(t,{}); c=clk.get(t,{})
    rows.append(dict(t=t,fps=f,frame=1000/f,draws=d['draws'],tex=d.get('texture_mb',0),prep=d.get('preparing_ms',0),
      gfx=e['drm-engine-gfx']/f,comp=e['drm-engine-compute']/f,gfx_s=e['drm-engine-gfx'],vram=e['vram'],gtt=e['gtt'],ev=e['evict'],
      send=l.get('worked_send_ms',0),mapw=l.get('worked_map_ms',0),value=l.get('value_ms',0),led=led.get(t,0),
      busy=c.get('busy_ms',c.get('gpu_ms',0))))
print("clock keys:",list(next(iter(clk.values())).keys())[:20] if clk else None)
print("hora     fps  draws texMB | gfx_ms/fr comp/fr gfx%  | send map value | led | vramMB evictMB")
for r in rows:
    if r['fps']<22 or r['tex']>8:
        print(f"{dt.datetime.fromtimestamp(r['t'],dt.UTC):%H:%M:%S} {r['fps']:5.1f} {r['draws']:5.0f} {r['tex']:5.1f} | {r['gfx']:6.1f} {r['comp']:6.1f} {r['gfx_s']/10:5.1f} | {r['send']:5.1f} {r['mapw']:5.1f} {r['value']:5.1f} | {r['led']:4.1f} | {r['vram']:6.0f} {r['ev']:6.0f}")
R={k:np.array([r[k] for r in rows]) for k in rows[0]}
for name,m in (('pesados tex>10',R['tex']>10),('livianos tex<3',R['tex']<3),('lentos fps<20',R['fps']<20)):
    print(f"\n{name} n={m.sum()}: "+" ".join(f"{k}={R[k][m].mean():.1f}" for k in ('fps','frame','draws','tex','prep','gfx','comp','send','mapw','value','led','vram','ev')))
print("n total",len(rows))
for k in ('gfx','send','mapw','value','tex','draws'):
    print(k,"r(frame)=%.2f"%np.corrcoef(R[k],R['frame'])[0,1])
