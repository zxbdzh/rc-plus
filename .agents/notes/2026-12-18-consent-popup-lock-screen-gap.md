# consent 弹窗在锁屏 / 安全桌面上缺少守卫

日期：2026-12-18　状态：待处理（独立任务，不并入解锁与电源实现）

## 问题

`apps/remote-control/src/consent.rs:345-383` 的确认弹窗只有 `Kind::Text` 做了桌面守卫（`consent.rs:371-376`：非 Default 桌面或已锁屏时直接返回）。
`Kind::Files`、`Kind::Trusted`、`Kind::New`、`Kind::Remember` 没有守卫，锁屏或安全桌面上会真的画出来。

## 风险

弹窗线程会 `desktop::follow()` 到 Winlogon 桌面，而 helper 是 SYSTEM，窗口能创建成功。
此时远端主控端正通过 SendInput 操作同一个安全桌面，可以直接点掉本机的「允许」按钮。

## 建议修法

给所有 `Kind` 加同一道守卫：非 Default 桌面或控制台会话已锁时不弹窗，按拒绝处理。
先确认各调用点（`node/hosting.rs:525-526`、`:1451`、`node/pairing.rs:194`、`lobby/backend.rs:987`）在锁屏时的预期行为，再统一改。

## 验证

- 锁屏状态下触发各类请求，确认不出现弹窗且按拒绝处理。
- 未锁屏时原有弹窗行为不变。
