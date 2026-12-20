# RC Plus：首次切换、回退与更新

[English](rc-plus.en.md) · [RC Plus 发布页](https://github.com/zxbdzh/rc-plus/releases) · [上游 Remote Control](https://github.com/Peteroooooooo/remote-control)

RC Plus 是非官方分支，只发布 Windows x64 和 Android arm64。首次安装请从 `zxbdzh/rc-plus` 的[最新发布页](https://github.com/zxbdzh/rc-plus/releases/latest)下载，认准 `plus-vX.Y.Z-N` 标签。不要从上游、第三方镜像或调试构建做首次安装。程序自检不能证明一个来路不明的程序本身可信。

## Windows：从官方后台服务切换

**在被控电脑前操作，准备好本机登录方式。** 切换会短暂离线。它沿用已安装的程序路径、服务和数据目录，不创建第二台同 ID 的设备。没有安装原版服务的便携版不适用这个命令；全新安装直接运行 RC Plus 即可。

1. 保持原版服务在线，**不要点托盘「退出」**。结束远控、待确认请求、文件传输和远程终端；原版不能报告所有终端会话。如果设备列表不为空，至少让一台原来配对的设备一直在线，但不要正在控制。不要同时编辑设置或执行其他升级。
2. 从**同一次 RC Plus 发布**下载 `remote-control.exe` 和 `latest.json` 到新文件夹，不能覆盖原程序。正式版已内嵌匹配的登录组件。打开本机管理员 PowerShell，进入新文件夹，先运行：

   ```powershell
   .\remote-control.exe takeover .\latest.json
   ```

   看到 `Preflight only` 后，核对原版本、目标路径、配对数量和中转组数。预检只核对，不关大厅、不重启服务。没有看到预检成功、路径不对或数量不符时请停下。
3. 确认无误后，在同一窗口单独运行：

   ```powershell
   .\remote-control.exe takeover .\latest.json --apply
   ```

   记下 `Protected backup` 后的路径。备份校验成功后才会关闭原大厅、停服务、替换程序并重启。服务就绪后，程序会比对设备 ID、配对及免确认权限、中转和设置；有配对时，最多等 60 秒，必须有一台切换前在线的原配对设备重新在线。临时发现的设备不算。原来没有配对时只验证服务及配置。
4. 看到 `RC Plus is running` 后，从**原安装路径**重新打开大厅。用原配对设备发起一次连接，确认能看到画面，再检查原来的设置。显示在线不等于已验证桌面控制。迁移不会自动开启远程解锁或电源操作。

### 如果切换失败

- 预检失败：先检查原服务是否运行、是否为更旧的 `X.Y.Z` 官方版、是否有旧设备在线，以及 EXE 和清单是否同版。不要卸载服务或重新生成设备身份。已经是 RC Plus 的设备走普通更新。
- 替换或重连验证失败：程序会尝试恢复原 EXE 并重启原服务，**不会自动拿备份覆盖当前数据**。从原路径确认服务版本、设备 ID 和连接；可在服务实际数据目录查看 `update-result.json`，`rolled_back` 表示程序已回退。
- 断电、中断或提示 `rollback failed`：不要重复覆盖安装。保留 `update-state.json`、程序旁的 `.update-backup` 和受保护备份。管理员在本机核对原服务路径及 `--key` 指向的位置，先保留当前文件，再在停服状态下按需恢复同一次备份的 `original.exe.bak` 到原程序路径。只有核实数据确实损坏才恢复对应数据，避免丢失新配对或恢复已撤销的权限。重启原服务，核对版本和实际连接后再处理未完成的更新。

备份在 `%ProgramFiles%\Remote Control\before-plus-<时间戳>`，含原程序、设备身份和当时存在的 `devices.txt`、`settings.txt`。备份内的 `device.key` 对应服务实际使用的密钥文件，原文件名可能不同。**不要上传、分享或用备份启动第二个节点。**

<a id="windows-remote-actions"></a>

## Windows：关机、重启和解锁

假设用 A 控制 B。**在 B 的设置中决定 A 能做什么**。A 上对 B 的「连入免确认」控制的是 B 连入 A，跟这次操作无关。

- **关机、重启**：B 运行 RC Plus 后台服务、开启「允许远程关机/重启」，并把 A 列为「我的设备」。A 需要可控制的会话，观察模式不支持，电源操作不依赖 Windows Hello。
- **在哪里操作**：`1.3.6-2` 在大厅右键点击已保存的 Windows RC Plus 设备，或点卡片「···」即可；`1.3.6-1` 要先点「控制」，再打开远程桌面顶部「··· 更多」。离线或连接中时请等待就绪。点击后先连接或复用已有会话，再在会话窗口中核对 B 的名字；默认是「否」。如只想检查入口，请点「否」。
- **远程解锁**：B 需要后台服务和登录组件。先在 B 开启「允许远程解锁」，通过管理员确认，再验证当前管理员身份。关闭时无需这一步身份验证。仅可解锁已登录的会话，不能用于开机后首次登录。
- **选择验证方式（新版源码）**：B 开启时和 Windows 主控 A 发起解锁时，分别在本机验证。两种方式可用时，选「是」用 Windows Hello；选「否」打开 Windows 系统验证窗口，在系统提供的登录选项中选择账户密码。未设置 Hello 时直接打开系统账户验证。若系统不允许密码登录，请联系管理员。取消或验证失败不会自动改用另一种方式。
- **区分两次输入**：A 的本机验证使用 A 当前账户，RC Plus 不保存或发送这次验证的密码。之后如提示「解锁远程电脑」，才输入 B 的 Windows 账户密码（不是 PIN）。已有的远端密码保存规则不变。开关弹回时，查看开关下方的失败原因。
- **邀请有效期（1.3.6-4 起）**：电脑锁屏后发出的解锁邀请 5 分钟内有效，手机弹窗同时保留 5 分钟。密码错误或邀请过期后电脑立即补发新邀请，手机会再弹一次；手动取消后不再弹。

## Android：保留旧应用，重新配对

先在旧应用导出需要的键位分享码，再从 RC Plus 发布页安装 `remote-control.apk`（Android 10+，arm64）。包名是 `com.rc.android.plus`，不覆盖旧应用，也不能读取其私有数据。重新配置中转、配对、导入键位，实测连接后再决定是否保留旧应用。以后用同一签名的 RC Plus 包升级。

## 日常更新

两端在设置中检查更新；Windows 也可从已安装的 RC Plus 运行 `remote-control.exe update --check`。远程升级只用于已经切换的 Windows 设备，先更新主控端。不要在原版里点更新来切换渠道。

清单从 `ghfast.top`、`gh-proxy.com` 和 GitHub 直连查询；安装包按此顺序尝试，只使用自用仓库的路径，不回退到官方包。Windows 核验版本和 EXE 摘要的签名；这是更新签名，不是 Windows 发布者证书。Android 核验 APK 摘要、包名、版本和已安装应用的签名。如果校验失败，不要绕过提示安装。

## 维护者：首发和每日同步

默认不发布。创建公开 Fork 不等于授权公开本地历史、上传签名材料、首发、启用自动发布或替换任何现用安装。

### 首发前

- 单独确认发布范围，审阅待公开提交、历史、说明与构建脚本。仅向 `zxbdzh/rc-plus` 发布，不向上游写入。先在隔离 Windows 环境验收原版切换、重连失败回退，在 Android 验收安装和更新。不要用生产设备试迁移。
- 仅在获准后启用 Fork 的 GitHub Actions，保护 `main` 和 `plus-v*` 标签。GitHub 不支持在 Fork 仓库创建 environment，因此签名材料放**仓库级 Actions secrets**，不与受保护环境隔离；能修改工作流或推送标签的人即可读取。仓库变量 `RC_PLUS_UPDATE_PUBLIC_KEY`、`RC_PLUS_APK_CERT_SHA256` 分别为自用 Ed25519 公钥和 APK 证书 SHA-256（均为 64 位小写十六进制）。secrets 为 `RC_PLUS_UPDATE_SIGNING_KEY`、`RC_PLUS_ANDROID_KEYSTORE_B64`、`RC_PLUS_ANDROID_KEYSTORE_PASSWORD`、`RC_PLUS_ANDROID_KEY_ALIAS`、`RC_PLUS_ANDROID_KEY_PASSWORD`。签名材料由持有人保管、离线备份，不进仓库、聊天或日志。
- `CHANGELOG.md` 必须有对应版本的非空小节，例如 `## 1.3.6-1`。只写用户可感知的变化和必要操作。仓库变量 `RC_PLUS_RELEASE_ENABLED=true` 允许自用发布；只有指向自用 `main` 最新提交的新 `plus-vX.Y.Z-N` 标签触发。先核实首发结果，再独立确认是否恢复定时任务。

### 每日检查（Herdr hcron，本机时间 04:30）

1. 检查独立授权、任务状态、仓库、发布开关、工作区和上次发布。只以最近成功发布且与 `fork/main` 一致的提交为基线。工作区不干净、有未发布改动、标签或产物不完整、分支历史异常时停下报告。不要在其他人的工作上合并。
2. 只读跟踪 `Peteroooooooo/remote-control` 的 `main`，不等正式版。若 `origin/main` 已是基线祖先则跳过。否则逐项审阅新增提交，在独立分支合并，保留上游祖先关系。出现冲突、签名或工作流变化时停下人工复核，不自动选择任一方。
3. 按最近的上游正式版本递增自用修订号：`1.3.6-1` → `1.3.6-2`，上游升到 `1.3.7` 后从 `1.3.7-1` 开始。修订号范围 1–999，不复用旧标签。保护 Windows 解锁及电源权限、Android 长按拖拽、键盘翻页、输入法直输、游戏映射，以及自用源、签名、迁移与回退。
4. 更新版本说明，在仓库根按项目资源规则运行 `node .github/scripts/test-plus-release.mjs`、Windows 更新与兼容性测试（筛选见 [release.yml](../../.github/workflows/release.yml)）、Android 更新及受影响的键盘、触控、映射测试。检查 `git diff --check`，任何失败或测试缺失都停止。发布前再次核对远端仍为原基线。
5. 仅在授权范围内按顺序推送自用 `main` 和对应新标签，不强推。由 Actions 构建双端、签 APK 和 Windows 更新清单。核对成功的工作流、发布标签、`remote-control.exe`、`rc_logon.dll`、`remote-control.apk`、`latest.json`，确认双端版本、摘要及下载地址对应同一次发布，检查镜像与直连。失败、超时或结果不明先报告并核对，不自动重发。定时同步不安装客户端。
