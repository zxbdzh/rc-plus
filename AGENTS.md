# Remote Control — Agent 入口

模块地图、按模块定位文件表都在 `CLAUDE.md`，这里只写默认做法和不能破坏的硬约束。

## 默认做法

- 改代码后的验证一律走最轻量路径：`cargo check -p remote-control`、`cargo test -p <受影响包>`、debug 构建、`assembleDebug`。`release` 与 `android-dist` 开了 `lto = "fat"` + `codegen-units = 1`，只在用户明确要求发版或测最终包体时使用。
- 所有 cargo / gradle 命令在仓库根执行。
- 动过 crate 依赖后跑 `cargo test -p rc-proto --test crate_dag`。
- 开发细节（平台矩阵、发版、常见坑）见仓库技能 `.agents/skills/remote-control-dev/SKILL.md`。

## 硬约束

- **crate DAG**（`crates/rc-proto/tests/crate_dag.rs`）：`rc-proto` 不得（含传递）依赖 iroh / tokio / rusty-opus / noq-proto；`rc-audio` 不得依赖 iroh / tokio / noq-proto；`rc-node` 与 `rc-viewer` 互不依赖；`rc-ios` 不得依赖 `rc-android`。
- **headless 构建**：`--no-default-features` 必须能编过，且不得引入 pipewire / winit / egui / ffmpeg / libclang；只在 desktop 用的依赖放进 `desktop` feature 或目标平台依赖。
- **平台分层**：平台代码放 `src/mac/`、`src/linux/`、`src/unix/` 或 `#[cfg]`；自定义 cfg `win_mac_desktop` / `linux_desktop` 在 `apps/remote-control/build.rs` 声明 `check-cfg`，不要删。
- **移动端桥接**：`rc-android`（JNI）和 `rc-ios`（C ABI）保持薄层，逻辑进 `rc-mobile`；改 iOS 桥后跑 `python3 -I apps/rc-ios/scripts/check-bridge.py`。
- **vendor 补丁**：改 `vendor/{iroh,iroh-relay,netdev,netwatch}` 必须同步各自的 `PATCHES.md`。
- **profile**：不要擅自改 `Cargo.toml` 里 release 的包级 `opt-level = 3` 覆盖，以及 `android-dist` 的 `panic = "unwind"`（TLS crate 依赖 `catch_unwind`）。
- **安全边界**：文件传输相关测试不能以 root 运行；漏洞走 SECURITY.md 的私密报告，不要公开开 Issue。
- **产品内置技能**在 `apps/remote-control/src/term/skill.rs`（安装到用户机器 `~/.agents/skills/remote-control`），改它要同步 `term/mod.rs` 的断言测试；不要与仓库开发技能 `.agents/skills/remote-control-dev/` 混淆。

## 提交与文档

- 沿用仓库现有 Conventional Commits 风格（如 `fix(mac,displays): ...`），scope 用模块或平台名，带 `(#issue)`；CI 全部 `--locked`，改依赖要提交 `Cargo.lock`。
- 用户可见变化同步 `README.md` / `README.en.md`（及对应的 `docs/guides` 中英文件）和 `CHANGELOG.md`。
- 不要对不支持的平台承诺功能（见仓库技能里的平台矩阵）。
