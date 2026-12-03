//! 让 `dist/` 的变化能触发本 crate 重编。
//!
//! `src/api/static_assets.rs` 用 `#[derive(RustEmbed)] #[folder = "../../dist/"]` 把前端产物
//! **编译期**嵌进二进制。proc-macro 收集文件的时机是「本 crate 重编」，而 cargo 只看这个 crate
//! 的源码与依赖有没有变化——`dist/` 不在它的输入里。
//!
//! 于是下面这条链会静默带出旧前端：
//! ```
//! pnpm run build          # dist/ 更新
//! cargo build -p wb-shift-server   # cargo 认为 crate 无需重编 → 内嵌的还是旧 dist/
//! ```
//! 单文件分发形态下前端就在二进制里，这个坑的后果是「发出去的安装包带着上一版界面」，且没有任何
//! 编译告警。2026-12-03 实测踩到（R13 第二轮）：改了前端后重编 server，内嵌资源仍是旧的，
//! 要靠 `touch src/api/static_assets.rs` 强制重编才对。
//!
//! 这里只声明一个目录级依赖：`dist/` 下任何文件增删改都会让本 crate 重编。`dist/` 缺失时
//! （CI 的 rust-tests / msrv job 会先建空目录）同样只是「始终重编」，不会报错。
fn main() {
    println!("cargo:rerun-if-changed=../../dist");
}
