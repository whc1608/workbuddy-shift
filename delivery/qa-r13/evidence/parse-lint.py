"""把 eslint 输出解析成 (文件, 行, 列, rule) 列表，用于当前树与基线树逐条比对。"""
import io
import re
import sys

path = sys.argv[1]
text = io.open(path, encoding="utf-8", errors="replace").read()
rows = []
cur = None
for line in text.splitlines():
    file_line = re.match(r"^[A-Za-z]:[\\/].*?[\\/](?:p5-qa|lint-baseline)[\\/](.+)$", line)
    if file_line:
        cur = file_line.group(1).replace("\\", "/")
        continue
    warn = re.match(r"^\s+(\d+):(\d+)\s+warning\s+(.+)$", line)
    if warn and cur:
        rule = warn.group(3).strip().split()[-1]
        rows.append((cur, warn.group(1), warn.group(2), rule))
for row in rows:
    print(f"{row[0]}:{row[1]}:{row[2]} {row[3]}")
print(f"# total={len(rows)}")
