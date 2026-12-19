# Windows 锁屏免密解锁 + 远程关机/重启 — 需求设计

日期：2026-12-18　状态：已实现；自动解锁需本机授权，真机冒烟未做，见 §14。
依据：五轮需求访谈结论 + 对 `remote-control` 与 `F:\github\crossdesk` 的只读侦察。

## 1. 目标

主控端（桌面 + Android）在被控 Windows 电脑**已登录但锁屏**时，免输密码直接回到桌面；并能远程关机、重启。

## 2. 范围

**做**

- Windows 被控端：锁屏免密解锁（账号密码）、关机、重启。
- 主控端：桌面（Windows / macOS / Linux）+ Android。
- 解锁授权：被控端全局授权位（默认关），开启需在受控电脑本机完成管理员确认与 Windows Hello。
- 电源授权：被控端全局电源开关（默认关）+ 仅「我的电脑」设备 + 主控端二次确认。

**不做**

- 开机 / 重启后的首次登录免密（Windows 无用户会话，Credential Provider 拿不到请求）。
- PIN、Windows Hello、指纹、人脸作为解锁凭据。
- macOS / Linux 被控端解锁；macOS / Linux 被控端电源动作。
- 注销、睡眠、锁定等其它电源动作（锁定已有实现，不并入）。
- iOS 主控端。
- 键盘注入密码作为解锁或兜底手段。
- 被控端保存密码。
- Credential Provider DLL 签名（先不签，自用）。

## 3. 关键决策与理由

| 决策 | 选择 | 理由 |
|---|---|---|
| 解锁机制 | 自研 Credential Provider DLL，把密码交给 Winlogon/LSA | 密码不经过键盘事件，不会被本机键盘记录或输入法干扰；主控端已能注入键鼠，键盘注入虽然零安装但传输形态更差 |
| 密码存放 | 只存主控端系统凭据库 | 被控端被入侵也拿不到密码 |
| 传输通道 | 控制流新消息 + 能力位门控 | 解锁和关机都发生在已连接会话里；新 tag 会让旧对端直接断会话（`proto.rs:1584` 未知 tag 即 bail，`host.rs:2173` 解码失败即结束），必须双方声明能力才发 |
| 会话绑定 | iroh `Connection::export_keying_material` | 只有这条连接双方能算出同一段密钥，重连、换连接、旧会话重放全部失效；API 现成 |
| offer 身份签名 | 不做 | 连接已由 iroh 双向认证，会话绑定已证明消息来自这条连接；协议层不留签名字段（`crates/rc-proto` 已按此落地） |
| 授权 | 解锁：设备级独立开关；电源：全局开关 + 白名单 + 主控确认 | 解锁与电源风险不同，分开授权；避免开了一个就拿到全部 |
| 绑定方式 | 全局授权位存 `HKLM\SOFTWARE\RemoteControlUnlock`（SYSTEM + Administrators 可写、Users 只读），只能由提权进程在通过本机 Windows Hello 后写入 | 用户态 store 与大厅 IPC 可被远程注入键鼠或有终端权限的对端改写；`runas` 提权能点 UAC，不算本地授权的证明；本机 PIN 与生物特征远程拿不到。服务每次判断现读权威值，读失败即关闭。剩余边界：能提权到管理员的对端可直接改注册表 |
| 记住密码 | 主控端记住，每次解锁先过本机验证 | 手机丢失不会直接等于被控端桌面失守 |
| 失败处理 | 提示原因 + 删除已存密码 + 保留远端键鼠手动重试 | 密码变更后不会反复失败 |
| 关机执行 | 服务 SYSTEM helper 调 `InitiateSystemShutdownExW` | 不强制、不提权，锁屏时也可用；以用户身份走 `ExitWindowsEx` 会被组策略/UAC 拦 |
| 日志 | 解锁成功/失败、电源执行写本地日志，不含密码 | 便于排查与事后审计 |
| DLL 签名 | 先不签 | 仓库 tag 发布产物本就未签名（SignPath 生产证书未到位），证书到位后补签 |

## 4. 术语

- **解锁授权位**：机器级布尔位（`HKLM\SOFTWARE\RemoteControlUnlock\Enabled`），表示允许可控制本机的设备在锁屏时解锁；开启需本机 Windows Hello。
- **会话绑定**：由当前 QUIC 连接导出的 32 字节密钥材料，只在这条连接的双方可算。
- **密码信封**：主控端用一次性 X25519 公钥（HPKE：X25519 + HKDF-SHA256 + AES-128-GCM）封装的密码密文，`info` 与 AAD 都含会话绑定。
- **offer / submit / result**：被控端发起挑战、主控端提交密文、被控端回执的三段握手。

## 5. 解锁流程

1. 被控端探测到控制台会话已锁（`desktop::lock_screen_shown()`），且主控端已声明解锁能力、该设备已开解锁授权位 → 发 `offer`：一次性 X25519 接收公钥、nonce、账号 SID、会话绑定。
2. 主控端核对会话绑定与本端一致（连接已由 iroh 双向认证，绑定取自 TLS exporter，offer 不另加身份签名）→ 弹本机验证（见 §7）→ 取出密码 → HPKE 封装 → 发 `submit`。
3. 被控端校验 nonce、有效期、会话绑定仍一致，解密后写入共享内存（数据访问仅 SYSTEM；控制台用户 ACE 若保留只能是 read-control 元数据），置命名事件。
4. LogonUI 内的 Credential Provider 认领请求，`CredProtectW` 包裹密码，打包 `KERB_INTERACTIVE_UNLOCK_LOGON` 交给 Negotiate 包；被控端回 `result`：`accepted` / `rejected` / `expired`。
5. `rejected` / `expired`：主控端提示原因、删除已存密码，保留远端键鼠让用户自己在锁屏界面重试。

约束：

- 只读会话一律拒绝解锁与电源动作。
- 共享内存与事件都用 `Local\` 命名空间（按会话隔离）。
- 共享内存不给控制台用户数据权限：`CRYPTPROTECTMEMORY_CROSS_PROCESS` 下任何能读到密文的进程都能解，终端对端就是以该用户身份运行的。
- 交接只在服务模式（SYSTEM）提供；非服务模式不提供解锁。
- 密码在被控端只存在于内存与共享内存，消费后立即清零；有效期 10 秒级，超时即作废。
- Credential Provider 校验 LogonUI 进程号、共享内存属主 SID、账号 SID、nonce，防止串进程与重放。

## 6. 电源流程

1. 主控端在工具栏「更多」菜单点「关机」或「重启」→ 主控端弹二次确认。
2. 发 `PowerRequest { action, request_id }`（仅当双方声明能力、且该设备是「我的电脑」、且被控端电源开关已开）。
3. 被控端先回 `accepted` 回执，短暂延迟后用**当前状态重新复核**再执行；失败回 `rejected` + 原因码。
4. 执行前用现有 `goaway` 机制通知已连接的主控端（`CLOSE_SHUTDOWN`）。
5. 写本地日志。

## 7. 主控端本机验证

| 平台 | 方式 |
|---|---|
| Windows 桌面 | Windows Hello（`UserConsentVerifier`） |
| macOS 桌面 | 未接入：本轮不声明解锁能力，被控端不发 offer（待接 `LocalAuthentication` 或应用内确认） |
| Linux 桌面 | 未接入，同 macOS |
| Android | `BiometricPrompt` |

## 8. 协议改动（`crates/rc-proto/src/proto.rs`）

- 新增消息放在 50-59（服务模式）段内的空闲号，实现时按 tag 表逐个确认。
- `Hello.caps` 的 `u8` 已用满，走 Hello 尾部扩展加一个能力字节（旧解码器忽略尾部字节）。
- 主控端→被控端：`UnlockSubmit`、`PowerRequest`。
- 被控端→主控端：`UnlockOffer`、`UnlockResult`、`UnlockState`（是否装了 CP、是否开了开关）、`PowerState`（电源开关状态）。
- 所有新消息只在对方能力位声明支持时发送；`view/control.rs`、`view/mod.rs` 里的 `Msg::decode(...).unwrap()` 要改成不 panic，避免版本错配崩溃。

## 9. 影响模块

| 位置 | 改动 |
|---|---|
| `crates/rc-logon/`（新建，`cdylib`） | Credential Provider DLL，只依赖 `windows` 与最小集合，遵守 `crate_dag.rs` |
| `apps/remote-control/assets/logon/` | 内嵌 DLL（照 `vdisplay_driver.rs` 的 `include_bytes!` 范式） |
| `apps/remote-control/src/install.rs` | `install_credential_provider()` / `remove_credential_provider()`，注册表带备份、幂等、卸载还原（照 `set_sas_policy()` 范式）；DLL 放安装目录，不放 System32 |
| `apps/remote-control/src/reg.rs` | 可能需要补 `set_string`（写 CLSID 默认值） |
| `apps/remote-control/src/host.rs` | 新消息分支 + `host_message_allowed` 闸门（默认拒绝、只读拒绝） |
| `apps/remote-control/src/power.rs` | `InitiateSystemShutdownExW`（SYSTEM helper，`SeShutdownPrivilege`） |
| `apps/remote-control/src/store.rs` | 全局电源开关（解锁授权位不进用户态 store） |
| `apps/remote-control/src/unlock_auth.rs`（新建） | 授权位权威存储；命令 `unlock-auth on|off`；提权进程内的 Windows Hello 校验 |
| `apps/remote-control/src/toolbar/` | 「更多」菜单新增关机/重启；菜单项存在性断言同步 `toolbar/tests.rs` |
| `crates/rc-viewer`、`crates/rc-mobile`、`crates/rc-android` | 能力位声明、消息发送封装、JNI 接口 |
| `apps/remote-control/src/viewer_unlock/`（新建） | 桌面主控端：凭据存储（Windows 凭据管理器 / macOS 钥匙串 / Linux Secret Service）、offer 校验、封装、能力声明、本机验证；Android 在 `apps/rc-android`（Keystore + `EncryptedSharedPreferences`） |

## 10. 测试要点

- 协议：新消息往返；能力位未声明时双方都不发；旧对端收到新字段不崩。
- 纯逻辑单测：offer transcript、HPKE 封装与解封、会话绑定一致/不一致、有效期与重放、一次性接收密钥消费。
- 授权矩阵：只读会话、只读设备、未开开关、非「我的电脑」、开关中途关闭。
- Credential Provider 与共享内存没有自动化测试手段，需要人工冒烟：锁屏→解锁成功、密码错误→`rejected`、超时→`expired`、未安装 CP 时的提示。
- 电源：回执先于执行、执行前复核、已连接主控端收到关机通知。

## 11. 风险

- **未签名 DLL**：被 `LogonUI.exe` 加载的未签名 DLL 容易触发杀软/EDR 误报。
- **新 tag 断线**：任何漏掉能力位门控的发送都会让旧对端断会话。
- **跨进程结构对齐**：共享内存里的结构体必须与 DLL 端编译一致，注意 32/64 位与对齐。
- **本机验证降级**：Linux 主控只有应用内确认，安全性低于其它平台。

## 12. 实现前需确认的事实

- `proto.rs` tag 表 50-59 段的空闲号。
- `reg.rs` 是否已有 `set_string`。
- 被控端→主控端能力通告的现有消息范式（参考 `PrivacyScreenState`）。
- Android 现有 `SharedPreferences` 明文存储的位置，改 Keystore 的影响面。

## 13. 粗估

- 关机/重启：约半天（含授权、回执、通知、测试）。
- 锁屏解锁：约 2-3 天（含 CP DLL、协议、凭据存储、三端 UI、人工冒烟）。

## 14. 实现状态（2026-12-18）

已合入 main：
- 协议与 `rc-unlock`（一次性 HPKE 信封、会话绑定）、`rc-viewer` 能力协商。
- 被控端：`rc-logon`（Credential Provider + SYSTEM 共享内存交接）、受保护目录安装、一次性挑战与绑定校验、授权位（`unlock_auth`）。
- 远程电源：Windows 服务关机/重启、默认关闭的全局开关、「我的设备」限制、回执先于执行并复核。
- 主控端：Android（Keystore + `EncryptedSharedPreferences`、生物识别、二次确认）；Windows 桌面（凭据管理器、Windows Hello、菜单入口）。
- macOS / Linux 桌面主控端：本轮不声明解锁能力。

未验证（需人工冒烟）：
- 真实关机 / 重启；Credential Provider 与共享内存；Windows Hello 开启授权与解锁；Android 真机；macOS 主控端电源确认框（未编译）。
- 本机无 `cargo-ndk`，Android 的 `librc_android.so` 未产出，JNI 未在 Android 目标上编译。
