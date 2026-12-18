---
name: remote-control-dev
description: 开发本仓库（remote-control）时使用：构建/测试命令矩阵、平台功能矩阵、发版步骤、改代码前必须守的约束。区别于产品安装给用户的 remote-control 技能（操作另一台电脑）。
---

# remote-control 仓库开发速查

先读根 `AGENTS.md`（硬约束）和 `CLAUDE.md`（模块地图）。

## 1. 日常调试（默认）

```bash
cargo check -p remote-control
cargo test -p rc-ident -p rc-proto -p rc-stream -p remote-control
cargo build -p remote-control
cargo test -p rc-proto --test crate_dag            # 动 crate 依赖后必跑

# Linux headless（CI 同款，禁止桌面/解码原生依赖）
cargo build --locked -p remote-control --no-default-features
cargo test --locked -p remote-control --bin remote-control [filter]

# Android
cargo ndk -t arm64-v8a -P 29 -o apps/rc-android/app/src/main/jniLibs build -p rc-android
gradle --no-daemon -p apps/rc-android :app:testDebugUnitTest
gradle --no-daemon -p apps/rc-android :app:assembleDebug

# iOS 桥一致性
python3 -I apps/rc-ios/scripts/check-bridge.py
```

## 2. 只在发版时用

`release` / `android-dist` 是 `lto = "fat"` + `codegen-units = 1`，编译很慢。

```bash
cargo build --release -p remote-control
cargo ndk -t arm64-v8a -P 29 -o apps/rc-android/app/src/main/jniLibs build --profile android-dist -p rc-android
RC_BUILD_VERSION=0.5.5 gradle --no-daemon -p apps/rc-android :app:assembleRelease
```

- `RC_BUILD_VERSION`（去掉 `v` 前缀）同时驱动 `build.rs` 的 `RC_APP_VERSION`、Android `versionName`/`versionCode`、iOS `MARKETING_VERSION`。
- iOS tag 必须等于 `ios-v$MARKETING_VERSION`。
- macOS 打包：`bash apps/remote-control/macos/make-app.sh`。

## 3. 平台矩阵（不要承诺未支持的功能）

- 不支持 Windows ARM64、网页版；手机只能做主控。
- macOS / Linux / iOS 为测试版；无真 HDR、AV1、USB 转发、远程开机。
- macOS / Linux 无虚拟屏、手柄、自动更新；Linux 桌面无隐私屏。
- 同一时间只允许一台主控。

## 4. 改代码时的坑

- `apps/remote-control` feature：`default = ["desktop", "wayland-host"]`，`wayland-host` 带入 pipewire/ashpd，`preview` 是假大厅 UI；headless 必须 `--no-default-features`。
- Linux FFmpeg 按 4 个 ABI 前缀 shim 动态加载（`apps/remote-control/build.rs` + `src/linux/ffmpeg*.c`），不要直接链接。
- CI 唯一的强警告门禁是 `linux-headless.yml` 里对 `remote-control` 二进制加 `-D warnings`，不作用于 vendor。
- 改 `crates/rc-ios` 的 C 回调字段顺序或导出符号必须同步 Swift 侧，否则 `check-bridge.py` 失败。
- 运行时 CLI 的 `--admin` 权限可被 `set ai-admin off` 全局禁用，改权限逻辑时保留该开关。
- `spikes/desktop-probe` 有独立 `Cargo.lock`，不是 workspace 成员。
- `.github/ISSUE_TEMPLATE/config.yml` 只有联系链接，没有工单模板；提交 Issue/PR 前先按用户要求在正文给出草稿。
