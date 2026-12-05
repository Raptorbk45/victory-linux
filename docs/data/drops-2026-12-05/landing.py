import re,sys,datetime as dt,statistics as st
A=re.compile(r'\x1b\[[0-9;]*m'); sec={}; land={}
for raw in open(sys.argv[1],errors='replace'):
    s=A.sub('',raw); m=re.match(r'(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)',s)
    if not m: continue
    t=m[1]
    if 'stats: second' in s:
        g=lambda k: float(re.search(k+r'=([\d.]+)',s)[1]); sec[t]=(g('fps'),g('texture_mb'),g('draws'))
    elif 'submissions sent ahead per frame' in s:
        n=lambda pat: float(re.search(pat,s)[1])
        land[t]=dict(ahead=n(r'per frame: ([\d.]+)'),total=n(r'landing [\d.]+ \(([\d.]+) ms'),
          value=n(r'memory value [\d.]+ \(([\d.]+) ms'),read=n(r'title memory read [\d.]+ \(([\d.]+) ms'),
          step=n(r'a step of ours [\d.]+ \(([\d.]+) ms'),air=n(r'lists in the air [\d.]+ \(([\d.]+) ms'),
          sync=n(r'present [\d.]+ \(([\d.]+) ms'),fence=n(r'blocking fence wait [\d.]+ \(([\d.]+) ms'),
          metbop=n(r'; ([\d.]+) waits for memory values met'))
for name,c in (('pesados tex>10',lambda v:v[1]>10),('livianos tex<3',lambda v:v[1]<3),('lentos fps<20',lambda v:v[0]<20)):
    g=[land[t] for t in land if t in sec and sec[t][2]>800 and c(sec[t])]
    if g: print(f"{name:15s} n={len(g):3d} "+" ".join(f"{k}={st.mean(x[k] for x in g):.2f}" for k in g[0]))
