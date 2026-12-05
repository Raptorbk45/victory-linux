import re,sys,statistics as st
A=re.compile(r'\x1b\[[0-9;]*m'); sec={}; tw={}; ip={}; ls={}; modes={}; room={}
def kv(s): return {k:(float(v) if '/' not in v else tuple(float(x) for x in v.split('/'))) for k,v in re.findall(r'(\w+)=([\d./]+)',s)}
for raw in open(sys.argv[1],errors='replace'):
    s=A.sub('',raw); m=re.match(r'(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)',s)
    if not m: continue
    t=m[1]
    if 'stats: second' in s: sec[t]=kv(s.split('stats: second')[1])
    elif 'stats: texture_work' in s: tw[t]=kv(s.split('texture_work')[1])
    elif 'stats: index_pass' in s: ip[t]=kv(s.split('index_pass')[1])
    elif 'lane_stood' in s: ls[t]=kv(s.split('lane_stood')[1].split('top=')[0])
    elif 'texture_modes' in s: modes[t]=s.split('top=')[1].strip()
    elif 'the pass over textures picked by index per frame' in s: room[t]=s.split('per frame:')[1].strip()
def grp(c): return [t for t in sec if sec[t].get('draws',0)>800 and c(sec[t])]
for name,c in (('pesados tex>10',lambda v:v.get('texture_mb',0)>10),('livianos tex<3',lambda v:v.get('texture_mb',0)<3),('lentos fps<20',lambda v:v['fps']<20)):
    T=grp(c); print(f"\n== {name} n={len(T)} fps={st.mean(sec[t]['fps'] for t in T):.1f} draws={st.mean(sec[t]['draws'] for t in T):.0f} texMB={st.mean(sec[t]['texture_mb'] for t in T):.1f}")
    for D,nm in ((tw,'texture_work'),(ip,'index_pass'),(ls,'lane_stood')):
        g=[D[t] for t in T if t in D]
        if g: print(f"  {nm} (n={len(g)}): "+" ".join(f"{k}={st.mean(x.get(k,0) for x in g):.2f}" for k in g[0]))
    g=[tw[t] for t in T if t in tw]
    if g:
        w=st.mean(x['written_mb'] for x in g); sp=st.mean(x['span_mb'] for x in g)
        proc=st.mean(x['compare_mb']+x['looks_mb']+sum(v for k,v in x.items() if k.startswith('refresh_')) for x in g)
        print(f"  RATIO procesado/escrito={proc/max(w,1e-9):.1f}  span/escrito={sp/max(w,1e-9):.1f}  (escrito {w:.1f}, span {sp:.1f}, procesado {proc:.1f} MB/frame)")
    r=[room[t] for t in T if t in room][:2]
    for x in r: print("  room:",x[:400])
    mm=[modes[t] for t in T if t in modes][:2]
    for x in mm: print("  modes:",x[:300])
