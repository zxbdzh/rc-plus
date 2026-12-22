<div align="center">
  <img src="apps/remote-control/assets/icon.svg" width="72" alt="RC Plus" />
  <h1>RC Plus</h1>
  <p><strong>用 Android 手机、平板或另一台 Windows 电脑，控制自己的 Windows 桌面。</strong></p>
  <p><strong>简体中文</strong> · <a href="README.en.md">English</a></p>
  <p><a href="https://github.com/zxbdzh/rc-plus/releases/latest"><strong>下载 RC Plus</strong></a> · <a href="docs/guides/rc-plus.md">从原版切换</a> · <a href="docs/guides/android.md">手机操作指南</a> · <a href="CHANGELOG.md">更新记录</a></p>
</div>

RC Plus 是 [Remote Control](https://github.com/Peteroooooooo/remote-control) 的**非官方增强版**，无需注册账号。保留远程桌面、双向文件传输、剪贴板、虚拟屏、隐私屏和远程终端，主要改进手机上的拖拽、打字、游戏键位，以及 Windows 锁屏后的操作。

## 下载与安装

可直接点下表中的文件名下载，也可以打开[最新版本](https://github.com/zxbdzh/rc-plus/releases/latest)的 **Assets**。[历史版本](https://github.com/zxbdzh/rc-plus/releases)请认准 `plus-v` 标签。`Source code` 是源码，不是安装包。

| 使用场景 | 下载文件 | 怎么用 |
| --- | --- | --- |
| Windows 10 / 11 x64，新装 | [`remote-control.exe`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.exe) | 放在固定目录，双击运行。既可控制其他电脑，也可接受连接。 |
| Windows 已安装原版后台服务 | 同一版本的 [`remote-control.exe`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.exe) 和 [`latest.json`](https://github.com/zxbdzh/rc-plus/releases/latest/download/latest.json) | 放进**新文件夹**，在被控电脑前按[切换与回退指南](docs/guides/rc-plus.md)先做预检。 |
| Android 10 及以上，arm64 | [`remote-control.apk`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.apk) | 手机只做主控。可与原版共存，需重新配对；键位可用分享码迁移。 |

> [!IMPORTANT]
> **已有原版服务，不要覆盖原 EXE，也不要从托盘退出。** 结束远控、传输和远程终端。已有配对时，保持至少一台旧设备在线。正式切换会先备份，再核对设备 ID、配对、中转和设置；重连检查失败时会尝试恢复原程序。正式版 EXE 已内嵌登录组件，无需另外安装 `rc_logon.dll`。

## 第一次连接

1. 在被控电脑打开 RC Plus。手机和电脑在同一局域网时，直接从手机的「可用电脑」里选它。
2. 跨网络时，在电脑上显示二维码或复制本机连接码。手机点右上角 **＋** 扫码或粘贴；用另一台 Windows 电脑时，在大厅按 `Ctrl+V` 粘贴。
3. 在被控电脑核对请求方并允许连接。只给自己信任的设备开启免确认权限。

默认优先直连，公共节点不提供免费桌面中转。跨网连不上时，先看「设置 → 网络诊断」，再考虑[自建中转](docs/guides/home-relay.md)。GitHub 下载镜像只用于更新，不转发桌面画面。

## 只看画面、接管键鼠或传文件

以下功能需要两端都更新到支持它们的 RC Plus，**被控端为 Windows**。

- **仅观看**：在 Windows 或安卓的设备卡片「···」里选择「仅观看」。需要操作时再点「接管键鼠」。除被控端的「我的设备」外，需对方再次同意；重连后恢复仅观看。
- **单窗口投送**：安卓正常连接后，点窗口卡片，再点「只投此窗口」。投送时不能接管，窗口不可用也不会改传桌面。全屏画质菜单会显示实际传输的 4:2:0 或 4:4:4。[安卓操作说明](docs/guides/android.md)
- **双栏文件管理**：在被控电脑「设置 → 文件传输」选择共享文件夹，另一台已获授权的 Windows 电脑可从设备菜单打开双栏，拖动文件互传。共享默认关闭，不使用默认下载目录。[权限与操作说明](docs/guides/rc-plus.md)

## 安卓上怎么操作

| 想做什么 | 操作 |
| --- | --- |
| 拖文件、选文字 | 在触控板或直触模式下单指长按，震动后移动，松手释放左键。 |
| 点右键 | 双指轻点。单指长按不再触发右键。 |
| 输入中文 | 三指轻点或点悬浮键盘，确认候选词就发送到电脑。长文本可点输入框改用草稿。 |
| 按 `F5`、方向键或组合键 | 在电脑键盘上左右滑动或点底部圆点。第一页是字母数字，第二页是功能键与符号；两页都有 `Ctrl`、`Shift`、`Alt`、`Win`。 |
| 自定义游戏键位 | 在虚拟键鼠里添加右键模式键，分别调节右键视角球和开火瞄准的灵敏度，也能映射数字小键盘和鼠标侧键。 |

<details>
<summary>查看虚拟手柄和键鼠布局示例</summary>

<p align="center">
  <img src="docs/images/android-gamepad.png" width="376" alt="Android 屏幕虚拟手柄布局" />
  <img src="docs/images/android-kbm.png" width="376" alt="Android 虚拟键鼠布局" />
</p>

布局示例沿用上游截图。触控、键盘、手柄和键位分享见 [Android 操作指南](docs/guides/android.md)。

</details>

## Windows 锁屏和电源

需要常驻时，在被控电脑选择「设置 → 后台服务 → 安装」，按提示完成管理员确认。以下两项默认关闭，切换版本不会自动开启。

- **允许远程关机/重启**：在被控电脑上开启，并确认主控电脑在它的「我的设备」中。Windows 主控端 `1.3.6-2` 起可在设备右键或卡片「···」中直接选择；`1.3.6-1` 的入口在远程桌面顶部「··· 更多」。先连入，再核对电脑名并确认；关机后 RC Plus 无法远程开机。
- **允许远程解锁**：在被控电脑上开启，需管理员确认和 Windows Hello 验证。Windows 主控端也需要可用的 Hello。只用于解锁已登录的会话，不适用于开机后首次登录。

两项权限互相独立。主控端的「连入免确认」管的是反方向，详见[操作位置和授权排查](docs/guides/rc-plus.md#windows-remote-actions)。

## 更新与兼容性

在 RC Plus 设置里手动检查更新。`1.3.6-2` 表示基于上游 `1.3.6` 的第 2 个修订版。下载按 `ghfast.top` → `gh-proxy.com` → GitHub 直连的顺序尝试，只取 `zxbdzh/rc-plus` 的发布文件，不回退到原版。

Windows 校验更新清单中版本和 EXE 摘要的签名，这不等于 Windows 发布者证书。Android 校验 APK 摘要、包名、版本和签名。校验失败时请停止安装。

本仓库只发布 Windows x64 和 Android arm64。其他平台请查看[上游项目](https://github.com/Peteroooooooo/remote-control)，不要假定不同版本的客户端和中转一定兼容。同一时间只允许一台主控，暂不支持 Windows ARM64、网页版或手机被控。

## 更多用法

- [首次切换、失败回退与日常更新](docs/guides/rc-plus.md) · [Windows 批量部署与远程运维](docs/guides/remote-deploy.md)
- [家宽自建中转](docs/guides/home-relay.md) · [rc-relay 配置与证书](apps/rc-relay/README.md)
- 在「设置 → AI 集成」安装配套技能。只向可信设备授权；可用 `remote-control.exe set ai-admin off` 禁用远程命令提权。

<details>
<summary>Windows 常用命令（PowerShell）</summary>

在程序所在目录运行。将示例里的 <code>laptop</code> 换成自己的已授权设备名。

```powershell
.\remote-control.exe devices
.\remote-control.exe view laptop
.\remote-control.exe shell laptop
.\remote-control.exe cp .\src laptop:Desktop --exclude target
.\remote-control.exe doctor
.\remote-control.exe update --check
.\remote-control.exe --help
```

</details>

## 许可与致谢

感谢 [Peteroooooooo/remote-control](https://github.com/Peteroooooooo/remote-control) 及其贡献者。RC Plus 沿用 [AGPL-3.0](LICENSE)，由本仓库独立发布。上游的签名、审批和支持政策不适用于本分支。
