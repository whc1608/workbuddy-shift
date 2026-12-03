// 一次性分析脚本（证据用，非仓库门禁）：把 `#[test]` 属性清单与实际收集清单做集合差。
// 用法：node delivery/qa-r13/evidence/diff37.mjs <rootDir> <collectedFile> <outJson>
import { readFileSync, writeFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const [root, collectedFile, outJson] = process.argv.slice(2);
const ATTR = /^\s*#\[(?:tokio::)?test\b[^\]]*\]\s*$/;

function walk(dir, acc = []) {
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) walk(full, acc);
    else if (entry.endsWith(".rs")) acc.push(full);
  }
  return acc;
}

/** 从 `#[test]` 属性往回收集同属一个属性块的行（cfg / ignore / should_panic ...）。 */
function attributeBlock(lines, index) {
  const block = [lines[index].trim()];
  for (let i = index - 1; i >= 0; i -= 1) {
    const text = lines[i].trim();
    if (text === "" || text.startsWith("//")) break;
    if (text.endsWith("]") && (text.startsWith("#[") || text.startsWith("#!["))) {
      block.unshift(text);
      continue;
    }
    break;
  }
  return block;
}

/** 属性块之后（跳过其它属性/空行）的第一个 `fn NAME`。 */
function fnAfter(lines, index) {
  for (let i = index + 1; i < lines.length; i += 1) {
    const text = lines[i];
    const match = /\bfn\s+([A-Za-z0-9_]+)/.exec(text);
    if (match) {
      // 属性块之后第一个 fn 即可：中间不会有别的 fn 抢在前面。
      return { name: match[1], line: i + 1 };
    }
  }
  return { name: null, line: null };
}

const found = [];
for (const file of walk(root)) {
  const lines = readFileSync(file, "utf8").split(/\r?\n/);
  lines.forEach((line, i) => {
    if (!ATTR.test(line)) return;
    const { name, line: fnLine } = fnAfter(lines, i);
    found.push({
      file: relative(root, file),
      line: i + 1,
      fnLine,
      name,
      block: attributeBlock(lines, i),
    });
  });
}

const collected = readFileSync(collectedFile, "utf8")
  .split(/\r?\n/)
  .filter(Boolean)
  .map((full) => ({ full, bare: full.split("::").pop() }));

const collectedBare = new Map();
for (const item of collected) {
  const list = collectedBare.get(item.bare) ?? [];
  list.push(item.full);
  collectedBare.set(item.bare, list);
}

const attrBare = new Map();
for (const item of found) {
  const list = attrBare.get(item.name) ?? [];
  list.push(item);
  attrBare.set(item.name, list);
}

const missing = found.filter((item) => !collectedBare.has(item.name));
const duplicatedNames = [...attrBare.entries()].filter(([, list]) => list.length > 1);
const collectedDuplicates = [...collectedBare.entries()].filter(([, list]) => list.length > 1);

writeFileSync(
  outJson,
  JSON.stringify(
    {
      attributes: found.length,
      collected: collected.length,
      missingCount: missing.length,
      missing,
      duplicatedNames: duplicatedNames.map(([name, list]) => ({
        name,
        occurrences: list.map((item) => `${item.file}:${item.line}`),
      })),
      collectedDuplicates: collectedDuplicates.map(([name, list]) => ({ name, fulls: list })),
    },
    null,
    2,
  ),
);
console.log(
  `attributes=${found.length} collected=${collected.length} missing=${missing.length} dupNameGroups=${duplicatedNames.length}`,
);
