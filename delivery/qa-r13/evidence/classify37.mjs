// 一次性分析脚本（证据用）：把 37 条差额逐条归类，输出可核对的表。
// 用法：node delivery/qa-r13/evidence/classify37.mjs delivery/qa-r13/evidence/diff37-core-lib.json
import { readFileSync, writeFileSync } from "node:fs";

const file = process.argv[2];
const data = JSON.parse(readFileSync(file, "utf8"));
const outFile = process.argv[3] ?? file.replace(/\.json$/, "-classes.json");

/** 这是「文件从未被 include!/mod 声明」的那一份死副本，单独归一类。 */
const DEAD_FILE = "src\\modules\\vscode_session_sync\\tests\\exec.rs";
/** 模块声明处被 cfg 门控（属性上没有 cfg），需人工登记。 */
const MODULE_GATED = new Map([
  ["src\\modules\\linux_keyring.rs:115", 'modules/mod.rs:26 `#[cfg(target_os = "linux")] pub mod linux_keyring;`'],
]);

function classify(item) {
  if (item.file.startsWith("tests\\")) return "在别的 target（集成测试 src/wb-shift-core/tests/，--lib 不收、--all-targets 收）";
  if (item.file === DEAD_FILE) return "文件从未被 include!/mod 声明（死副本，永不编译）";
  const key = `${item.file}:${item.line}`;
  if (MODULE_GATED.has(key)) return "父模块声明处 cfg 门控（属性本身无 cfg）";
  const cfg = item.block.find((line) => line.includes("cfg("));
  if (cfg) return `属性级 cfg 门控：${cfg}`;
  return "未归类（需要人工看）";
}

const buckets = new Map();
for (const item of data.missing) {
  const key = classify(item);
  const list = buckets.get(key) ?? [];
  list.push(item);
  buckets.set(key, list);
}

// 4 条被同名用例掩盖的属性：不在 missing 里，但组合起来才是完整的 37。
const masked = [
  "src\\modules\\vscode_session_sync\\tests\\exec.rs:3 | index_written_before_baseline_commit_settles_identical",
  "src\\modules\\vscode_session_sync\\tests\\exec.rs:69 | already_applied_does_not_rewrite_expected_message_files",
  "src\\modules\\vscode_session_sync\\tests\\exec.rs:120 | restore_dir_reports_failure_with_backup_path",
  "src\\modules\\vscode_session_sync\\tests\\exec.rs:202 | rollback_index_reports_failure_with_backup_path",
];

const lines = [];
lines.push("# 37 条差额逐条归类", "");
let total = 0;
for (const [key, list] of buckets) {
  lines.push(`## ${key} — ${list.length} 条`, "");
  for (const item of list) lines.push(`- \`${item.file}:${item.line}\` \`${item.name}\``);
  lines.push("");
  total += list.length;
}
lines.push("## 被同名用例掩盖、只能靠人工核对的 4 条", "", ...masked.map((m) => `- \`${m}\``), "");
lines.push(`## 合计`, "", `- missing（按裸函数名比对）= ${data.missing.length}`, `- 其中集成测试 target = ${(buckets.get("在别的 target（集成测试 src/wb-shift-core/tests/，--lib 不收、--all-targets 收）") ?? []).length}`, `- src/ 内未收集 = ${total - ((buckets.get("在别的 target（集成测试 src/wb-shift-core/tests/，--lib 不收、--all-targets 收）") ?? []).length)}`, `- 死副本 exec.rs 内未被掩盖的 = ${(buckets.get(DEAD_FILE) ?? []).length}（另有 4 条被同名用例掩盖）`, "");

writeFileSync(outFile, lines.join("\n"));
console.log(lines.join("\n"));
console.log(`\nattributes=${data.attributes} collected(lib)=${data.collected} sum(missing)=${total}`);
