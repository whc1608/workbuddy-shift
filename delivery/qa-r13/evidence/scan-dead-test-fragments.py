"""证据脚本：扫描 src/**/tests/*.rs 里从未被 include!/#[path]/mod 挂载的测试片段。

Rust 2018 解析规则：`foo.rs` 的子模块在 `foo/` 目录下；只有 `mod.rs` 的子模块同目录。
"""
import re
import pathlib

texts = {p: p.read_text(encoding="utf-8", errors="replace") for p in pathlib.Path("crates").rglob("*.rs")}


def resolve_mod(decl_file, stem):
    d = decl_file.parent
    base = d if decl_file.name == "mod.rs" else d / decl_file.stem
    return {base / (stem + ".rs"), base / stem / "mod.rs"}


cands = [p for p in pathlib.Path("crates").rglob("src/**/tests/*.rs") if p.name != "mod.rs"]
dead = []
for p in sorted(cands):
    tp = p.resolve()
    hit = None
    for q, t in texts.items():
        if q.resolve() == tp:
            continue
        for m in re.finditer(r'include!\s*\(\s*"([^"]+)"\s*\)', t):
            if (q.parent / m.group(1)).resolve() == tp:
                hit = "include! from " + str(q)
                break
        if hit:
            break
        for m in re.finditer(r'\bmod\s+([A-Za-z0-9_]+)\s*;', t):
            if m.group(1) != p.stem:
                continue
            if tp in {r.resolve() for r in resolve_mod(q, p.stem)}:
                hit = "mod " + p.stem + "; from " + str(q)
                break
        if hit:
            break
    if hit is None:
        n = len(re.findall(r"#\[(?:tokio::)?test\b", texts[p]))
        dead.append((p, n))

print("candidates:", len(cands), "unmounted:", len(dead))
for p, n in dead:
    print("  ", p, "#[test]=", n)
