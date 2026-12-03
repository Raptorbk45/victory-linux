#!/usr/bin/env python3
"""Chooses the pipelines to make: for each target, every pipeline of the catalogue that
holds it and that earlier runs drew with (early-pipelines.txt); when none, every one that holds it."""
import collections, csv
X = "/home/emilianolx/victorylinux/.scratch/victory-xmem"
P = X + "/local/cache/pipelines/"
early = set(open(P+"early-pipelines.txt").read().split())
fus = set(l.split()[0] for l in open(P+"first-use-s.txt") if l.strip())
fux = set(l.split()[0] for l in open(P+"first-use-x.txt") if l.strip())
by = collections.defaultdict(list); pipes = {}
for l in open("pipelines.tsv"):
    n, key, g, st, sh = l.rstrip("\n").split("\t")
    pipes[int(n)] = (key, g, st, sh)
    for s in sh.split(): by[s.split(":")[1]].append(int(n))
T = list(csv.DictReader(open("targets.tsv"), delimiter="\t"))
chosen = {}
for t in T:
    c = by.get(t["dxil_hash"], [])
    e = [n for n in c if pipes[n][0] in early]
    for n in (e or c):
        chosen.setdefault(n, []).append(t["dxil_hash"])
with open("selected.tsv", "w") as o:
    o.write("index\tkey\tgraphics\tstate\tshaders\tearly\tfirst_use_s\tfirst_use_x\ttargets\n")
    for n in sorted(chosen):
        key, g, st, sh = pipes[n]
        o.write(f"{n}\t{key}\t{g}\t{st}\t{sh}\t{int(key in early)}\t{int(key in fus)}\t{int(key in fux)}\t{' '.join(chosen[n])}\n")
print(len(chosen), "pipelines for", len(T), "targets")
