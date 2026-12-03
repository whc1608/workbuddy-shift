/**
 * 会话契约的统一出口（重导出桶）。
 *
 * 687 行时按域拆成两个文件（阈值 700，见 `docs/ARCHITECTURE.md` 的「仍未拆分的 >500 行
 * 文件」豁免表）：
 *
 * - [`./session-copy`](./session-copy.ts)：复制 / 迁移 / 归档回执 / 复制与同步预览 /
 *   同步执行报告 / 未完成写入——都是「一次写入动作的结果形状」；
 * - [`./session-link`](./session-link.ts)：会话行、关联组成员与预览、正文读取诊断、
 *   按客户端分派的关联组目录——都是「关联关系与现状」。
 *
 * 本文件保持为重导出桶：`src/lib/types/index.ts` 的 `export * from "./session"` 以及既有
 * `import { X } from "./session"` / `from "@/lib/types"` 的调用点**零改动**。
 * 拆分只移动声明位置，不改任何成员名、字段名、可选性或字段顺序。
 */

export * from "./session-copy";
export * from "./session-link";
