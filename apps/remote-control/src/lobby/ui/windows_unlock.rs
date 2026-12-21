use super::*;
use crate::viewer_unlock::{self, Accounts};

pub(super) struct Settings {
    accounts: Accounts,
    edit: Option<String>,
    remember: bool,
    clear_old: bool,
}

impl App {
    pub(super) fn open_unlock_settings(&mut self, d: &Dev) {
        if backend::PREVIEW {
            self.b.preview_only();
            return;
        }
        match Accounts::load(d.id) {
            Ok(accounts) => self.unlock_settings = Some(Settings {
                accounts, edit: None, remember: false, clear_old: false,
            }),
            Err(e) => self.toast(Tone::Err, format!("{}: {e}", tr("无法读取解锁设置", "Cannot read unlock settings"))),
        }
    }

    pub(super) fn unlock_dialog(&mut self, ctx: &egui::Context, snap: &Snap) {
        let Some(mut settings) = self.unlock_settings.take() else { return };
        let Some(d) = snap.devs.iter().find(|d| d.id == settings.accounts.peer && d.listed && d.ask == Ask::None) else { return };
        let dialog = egui::Modal::new(Id::new("windows-unlock"))
            .frame(Frame::new().fill(pal().pop).stroke(Stroke::new(1.0, pal().stroke)).corner_radius(12).inner_margin(20))
            .show(ctx, |ui| settings.show(ui, &d.name));
        if dialog.should_close() { return; }
        if !dialog.inner {
            self.unlock_settings = Some(settings);
            return;
        }
        let result = if settings.clear_old {
            viewer_unlock::clear_legacy().map(|_| tr("已清除本机旧版解锁密码", "Legacy unlock passwords cleared"))
        } else if let Some(key) = settings.edit {
            if !settings.remember {
                settings.accounts.delete(&key).map(|_| tr("已忘记密码并关闭自动解锁", "Password forgotten and auto-unlock disabled"))
            } else {
                // 本机验证与系统密码框在独立线程上运行；界面状态中不存密码。
                let owner = self.hwnd.0 as isize;
                let backend = self.b.clone();
                let title = format!("{} · {}", tr("预存 Windows 密码", "Preset Windows password"), d.name);
                std::thread::spawn(move || {
                    let result = viewer_unlock::preset(owner, &key, &title).and_then(|secret| {
                        let Some(secret) = secret else { return Ok(false) };
                        anyhow::ensure!(backend.snap().devs.iter().any(|d| d.id == settings.accounts.peer && d.listed && d.ask == Ask::None),
                            "{}", tr("设备配对已变化", "Device pairing changed"));
                        settings.accounts.replace(&key, &secret)?;
                        Ok(true)
                    });
                    match result {
                        Ok(false) => (),
                        Ok(true) => backend.unlock_notice(Tone::Ok, tr("密码已预存，下次解锁时请核对账号", "Password saved. Confirm the account at the next unlock.").into()),
                        Err(e) => backend.unlock_notice(Tone::Err, format!("{}: {e}", tr("未保存密码", "Password not saved"))),
                    }
                });
                return;
            }
        } else { return };
        match result {
            Ok(msg) => self.toast(Tone::Ok, msg),
            Err(e) => self.toast(Tone::Err, format!("{}: {e}", tr("无法更新解锁设置", "Cannot update unlock settings"))),
        }
    }
}

impl Settings {
    fn show(&mut self, ui: &mut egui::Ui, name: &str) -> bool {
        ui.set_width(414.0_f32.min(ui.ctx().content_rect().width() - 64.0));
        ui.spacing_mut().item_spacing.y = 10.0;
        let title = format!("{} · {name}", tr("Windows 解锁", "Windows unlock"));
        ui.add(egui::Label::new(RichText::new(&title).font(bold(17.0)).color(pal().text)).truncate()).on_hover_text(title);
        let preset = tr("预存密码", "Preset password");
        let pending = self.accounts.pending();
        let (apply, enabled, danger) = if self.clear_old {
            ui.label(tr("清除本机所有未迁移的旧密码？这会影响其他电脑，不影响新绑定的账号。",
                "Clear all unmigrated passwords on this PC? This affects other computers, not newly linked accounts."));
            (tr("确认清除旧密码", "Clear legacy passwords"), true, true)
        } else if let Some(key) = &self.edit {
            let record = self.accounts.get(key);
            let label = record.map(|r| r.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(preset);
            ui.add(egui::Label::new(label).truncate()).on_hover_text(label);
            ui.checkbox(&mut self.remember, tr("记住密码并在连接时自动解锁", "Remember password and unlock automatically on connect"));
            if self.remember {
                ui.label(tr("能使用这台已解锁电脑的人也可能进入远程桌面。", "Anyone using this unlocked PC could open the remote desktop."));
                if record.is_some() {
                    ui.label(tr("覆盖后将暂停自动解锁，直至再次核对账号并成功解锁。", "Replacing the password pauses auto-unlock until the next verified unlock."));
                }
            } else if record.is_some() {
                ui.label(tr("确认关闭自动解锁并忘记本机这条密码？", "Disable auto-unlock and forget this password on this PC?"));
            }
            let label = match (record.is_some(), self.remember) {
                (true, false) => tr("确认忘记", "Forget password"),
                (true, true) => tr("验证并覆盖", "Verify and replace"),
                _ => tr("验证并保存", "Verify and save"),
            };
            (label, record.is_some() || self.remember, !self.remember)
        } else {
            ui.label(RichText::new(tr("首次解锁时核对账号。旧密码可在那时启用，无需重输。",
                "Confirm the account at the first unlock. Enable an older saved password there without retyping it.")).color(pal().text2));
            egui::ScrollArea::vertical().max_height(184.0).show(ui, |ui| {
                for r in &self.accounts.entries {
                    let label = if r.name.is_empty() { preset } else { &r.name };
                    let state = if r.active { tr("已开启", "Enabled") } else { tr("待核对账号", "Needs confirmation") };
                    let row = format!("{state} · {label}");
                    if ui.add(egui::Label::new(RichText::new(row).font(font(13.5)).color(pal().text))
                        .truncate().sense(Sense::click())).on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.edit = Some(r.target.clone());
                        self.remember = true;
                    }
                }
                if self.accounts.get(&pending).is_none() && Btn::new(preset).show(ui).clicked() {
                    self.edit = Some(pending);
                    self.remember = false;
                }
            });
            if Btn::new(tr("清除本机全部旧版密码…", "Clear all legacy passwords…")).look(Look::Link).show(ui).clicked() {
                self.clear_old = true;
            }
            (tr("完成", "Done"), true, false)
        };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = Btn::new(apply).look(if danger && enabled { Look::Danger } else { Look::Primary }).enabled(enabled).show(ui).clicked();
            if (self.edit.is_some() || self.clear_old) && Btn::new(tr("取消", "Cancel")).look(Look::Ghost).show(ui).clicked() {
                self.edit = None;
                self.clear_old = false;
            }
            clicked
        }).inner
    }
}
