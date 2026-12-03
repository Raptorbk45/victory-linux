#!/usr/bin/env python3
"""Reads known-pipelines.bin (read-only) and writes pipelines.tsv: index, key, graphics flag, stage:hash16 ..."""
import struct, sys
X = "/home/emilianolx/victorylinux/.scratch/victory-xmem"
STAGES = ["vertex","pixel","domain","hull","geometry","compute","amplification","mesh"]
src = sys.argv[1] if len(sys.argv) > 1 else X + "/local/cache/pipelines/known-pipelines.bin"
b = open(src, "rb").read()
at = 0; n = 0
out = open("/tmp/opencode/isa/pipelines.tsv", "w")
while at + 4 <= len(b):
    (size,) = struct.unpack_from("<I", b, at)
    e = b[at+4:at+4+size]
    if len(e) < size: break
    key = e[:16].hex()
    cnt = e[16]
    sh = []
    p = 17
    for _ in range(cnt):
        sh.append(f"{STAGES[e[p]]}:{e[p+1:p+9].hex()}")
        p += 33
    g = e[p]
    state = e[p+1:]
    import hashlib
    out.write(f"{n}\t{key}\t{g}\t{hashlib.md5(state).hexdigest()[:8]}\t{' '.join(sh)}\n")
    at += 4 + size; n += 1
print(n, "pipelines; consumed", at, "of", len(b))
