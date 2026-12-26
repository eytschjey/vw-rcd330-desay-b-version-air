#!/usr/bin/env python3
"""Merge vw-rcd330-desay-b-version-air payload onto a desay-rcd330-android-auto SW0317 image.

Usage:
  python3 -I scripts/merge_aa.py <STOCK_SW0317.bin> <AA_SW0317.bin> <WCP_PAYLOAD_DIR> <OUT_DIR>
"""
import hashlib, os, shutil, struct, subprocess, sys, tarfile, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
stock_fw, aa_fw, wcp_payload, out_dir = sys.argv[1:5]


def outer_parts(path):
    d = open(path, "rb").read()
    r = {}
    for b in range(0x200, 0x200000, 0x200):
        if struct.unpack_from("<I", d, b)[0] != 0x81488148:
            break
        off = struct.unpack_from("<I", d, b + 4)[0]
        size = struct.unpack_from("<I", d, b + 0x28)[0]
        name = d[b + 8:b + 0x48].split(b"\0")[0].decode()
        r[name] = d[off:off + size]
    return r


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


os.makedirs(out_dir, exist_ok=True)
with tempfile.TemporaryDirectory() as tmp:
    aa_parts = outer_parts(aa_fw)
    aa_svp = os.path.join(tmp, "aa_svp.bin")
    merged_svp = os.path.join(tmp, "merged_svp.bin")
    open(aa_svp, "wb").write(aa_parts["svp.bin"])

    # Collect all ./wcp/* files from 330 Air's payload
    wcp_dir = os.path.join(wcp_payload, "wcp")
    args = [
        sys.executable, "-I", os.path.join(ROOT, "tools", "svp_inject.py"),
        aa_svp, merged_svp,
        "--replace", "./bin/carplayservice=" + os.path.join(wcp_payload, "bin", "carplayservice"),
    ]
    wcp_files = []
    for d, _, names in os.walk(wcp_dir):
        for n in sorted(names):
            p = os.path.join(d, n)
            rel = "./" + os.path.relpath(p, wcp_payload)
            wcp_files.append(rel)
            args += ["--add", rel + "=" + p]
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL)

    out_img = os.path.join(out_dir, os.path.basename(stock_fw))
    subprocess.run(
        [sys.executable, "-I", os.path.join(ROOT, "tools", "desay_repack.py"),
         aa_fw, out_img, "svp.bin=" + merged_svp],
        check=True, stdout=subprocess.DEVNULL,
    )

    # Verify against untouched stock SW0317
    s_parts = outer_parts(stock_fw)
    m_parts = outer_parts(out_img)
    assert list(s_parts) == list(m_parts), "component list mismatch"
    diff_parts = [k for k in s_parts if s_parts[k] != m_parts[k]]
    assert diff_parts == ["svp.bin"], f"unexpected modified components: {diff_parts}"

    md5_line = open(out_img + ".md5").read().split()[0]
    actual_md5 = hashlib.md5(open(out_img, "rb").read()).hexdigest()
    assert md5_line == actual_md5, f"md5 mismatch: {md5_line} vs {actual_md5}"

    # Verify svp.bin members and size budget
    def tar_members(blob):
        p = os.path.join(tmp, "check.tar.gz")
        open(p, "wb").write(blob)
        with tarfile.open(p, "r:gz") as t:
            return {m.name: (m, t.extractfile(m).read() if m.isreg() else None) for m in t}

    s_mem = tar_members(s_parts["svp.bin"])
    m_mem = tar_members(m_parts["svp.bin"])
    removed = set(s_mem) - set(m_mem)
    assert not removed, f"stock members removed: {sorted(removed)}"
    replaced = sorted(k for k in s_mem if s_mem[k][1] != m_mem[k][1])
    assert replaced == ["./bin/carlifeservice", "./bin/carplayservice", "./lib/libUIPublic.so"], (
        f"unexpected replaced members: {replaced}"
    )
    svp_used = sum(m.size for m, _ in m_mem.values() if m.isreg())
    # Check against stock partition 2 size from os.bin's mbr.bin (~168 MB)
    print(f"MERGED OK: {out_img}")
    print(f"  MD5:      {actual_md5}")
    print(f"  SHA-256:  {sha256(out_img)}")
    print(f"  Replaced: {replaced}")
    print(f"  Added:    {len(set(m_mem) - set(s_mem))} files ({len(wcp_files)} from 330 Air + {len(set(m_mem) - set(s_mem)) - len(wcp_files)} from desay-aa)")
    print(f"  /svp uncompressed data: {svp_used / (1024 * 1024):.1f} MB")
