//! 大厅文件管理。两栏各自导航，远端只持有相对于共享根的路径。
use super::*;
use crate::files::{self, shared::{self, Action, Outcome, Work}};
use rc_proto::files::{EntryKind, FilePath, Offer};
use std::{path::PathBuf, sync::mpsc::{self, Receiver, TryRecvError}};

#[derive(Default)]
pub(super) struct State {
    pub(super) picker: Option<card_files::PickResult>,
    panel: Option<Manager>,
}

struct Manager {
    peer: EndpointId,
    name: String,
    local: PathBuf,
    remote: FilePath,
    entries: [Vec<Offer>; 2],
    selected: Option<Selection>,
    picker: Option<card_files::PickResult>,
    pending: Option<Receiver<anyhow::Result<Outcome>>>,
    status: String,
    error: bool,
}

#[derive(Clone)]
struct Selection { side: usize, name: String }

fn picked(picker: &mut Option<card_files::PickResult>) -> Option<anyhow::Result<PathBuf>> {
    let result = picker.as_ref()?.try_recv();
    if matches!(result, Err(TryRecvError::Empty)) { return None; }
    *picker = None;
    match result.ok()? {
        Ok(paths) => paths.into_iter().next().map(Ok),
        Err(e) => Some(Err(e)),
    }
}

impl State {
    pub(super) fn open(&mut self, d: &Dev, b: &Backend) {
        let snap = b.snap();
        let home = crate::term_proc::home(false).unwrap_or_default();
        let local = files::default_download_dir(&home, (!snap.file_save_dir.is_empty()).then_some(snap.file_save_dir.as_str()), false)
            .ok().filter(|p| p.is_dir()).unwrap_or(home);
        let mut m = Manager {
            peer: d.id, name: d.name.clone(), local, remote: FilePath { relative: String::new() },
            entries: Default::default(), selected: None, picker: None, pending: None,
            status: String::new(), error: false,
        };
        m.refresh(b);
        self.panel = Some(m);
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, b: &Backend) -> Option<String> {
        if let Some(path) = picked(&mut self.picker) {
            match path {
                Ok(p) => match p.to_str().filter(|s| !s.contains(['\t', '\r', '\n'])) {
                    Some(dir) => b.act(&format!("set-shared-folder\t{dir}")),
                    None => return Some(tr("无法保存该路径", "Unsupported folder path").into()),
                },
                Err(e) => return Some(e.to_string()),
            }
        }
        let m = self.panel.as_mut()?;
        m.poll(ctx, b);
        let screen = ctx.content_rect();
        let mut close = false;
        let modal = egui::Modal::new(Id::new("shared-files"))
            .frame(Frame::new().fill(pal().solid).inner_margin(16).corner_radius(12))
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 64.0).min(860.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("双栏文件管理", "File manager")).font(bold(16.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button(tr("关闭", "Close")).clicked();
                        if ui.add_enabled(m.pending.is_none(), egui::Button::new(tr("刷新", "Refresh"))).clicked() { m.refresh(b); }
                    });
                });
                ui.add_space(8.0);
                let height = (screen.height() - 272.0).clamp(84.0, 430.0);
                ui.columns(2, |cols| {
                    for (side, col) in cols.iter_mut().enumerate() {
                        col.push_id(side, |ui| m.pane(ui, side, height, b));
                    }
                });
                ui.add_space(8.0);
                let message = if m.status.is_empty() {
                    tr("点击文件夹进入。拖动文件到另一栏，重名自动另存。", "Open folders with a click. Drag a file across to copy; duplicates are renamed.")
                } else { &m.status };
                ui.add(egui::Label::new(RichText::new(message).color(if m.error { pal().danger } else { pal().text2 })).wrap());
            });
        if close || modal.should_close() { self.panel = None; }
        None
    }
}

impl Manager {
    fn fail(&mut self, msg: impl std::fmt::Display) {
        self.status = msg.to_string();
        self.error = true;
    }

    fn load_local(&mut self, path: PathBuf) {
        match shared::list(&path) {
            Ok(items) => { self.local = path; self.entries[0] = items; self.selected = None; }
            Err(e) => self.fail(e),
        }
    }

    fn refresh(&mut self, b: &Backend) {
        self.status.clear();
        self.error = false;
        self.load_local(self.local.clone());
        self.remote_list(b);
    }

    fn remote_list(&mut self, b: &Backend) {
        self.entries[1].clear();
        self.selected = None;
        self.run(b, Action::List(self.remote.clone()));
    }

    fn run(&mut self, b: &Backend, action: Action) {
        let Some(handle) = b.file_transfer() else { return self.fail(tr("文件传输不可用", "File transfer unavailable")); };
        let (reply, rx) = mpsc::channel();
        match handle.request(FileCommand::Shared { peer: self.peer, work: Some(Work { action, reply }) }) {
            Ok(()) => self.pending = Some(rx),
            Err(e) => self.fail(e),
        }
    }

    fn poll(&mut self, ctx: &egui::Context, b: &Backend) {
        if let Some(p) = picked(&mut self.picker) {
            match p { Ok(p) => self.load_local(p), Err(e) => self.fail(e) }
        }
        let Some(rx) = &self.pending else { return };
        let result = rx.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.pending = None;
        match result {
            Ok(Ok(Outcome::Entries(items))) => self.entries[1] = items,
            Ok(Ok(Outcome::Saved(name))) => {
                self.refresh(b);
                if !self.error { self.status = format!("{} {name}", tr("已保存", "Saved")); }
            }
            Ok(Err(e)) => self.fail(format!("{}: {e}", tr("请检查共享目录和我的设备授权", "Check sharing and My Devices access"))),
            Err(_) => self.fail(tr("连接已关闭", "Connection closed")),
        }
    }

    fn transfer(&mut self, b: &Backend, item: Selection) {
        if self.pending.is_some() { return; }
        self.error = false;
        self.status = format!("{} {}", tr("正在复制", "Copying"), item.name);
        if item.side == 0 {
            self.run(b, Action::Send(self.local.join(item.name), self.remote.clone()));
        } else {
            match files::child(&self.remote, &item.name) {
                Ok(file) => self.run(b, Action::Fetch(file, self.local.clone())),
                Err(e) => self.fail(e),
            }
        }
    }

    fn pane(&mut self, ui: &mut egui::Ui, side: usize, height: f32, b: &Backend) {
        let local = side == 0;
        let idle = self.pending.is_none() && self.picker.is_none();
        let title = if local { tr("本机", "Local").to_owned() } else { format!("{} · {}", self.name, tr("共享", "Shared")) };
        ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
        ui.horizontal(|ui| {
            let has_parent = if local { self.local.parent().is_some() } else { !self.remote.relative.is_empty() };
            if ui.add_enabled(idle && has_parent, egui::Button::new(tr("上级", "Up"))).clicked() {
                if local { self.load_local(self.local.parent().unwrap().to_owned()); }
                else {
                    self.remote.relative = self.remote.relative.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_owned());
                    self.remote_list(b);
                }
            }
            if local && ui.add_enabled(idle, egui::Button::new(tr("选择", "Choose"))).clicked() {
                self.picker = Some(card_files::start_picker(ui, true));
            }
            let path = if local { self.local.display().to_string() } else { format!("/{}", self.remote.relative) };
            ui.add(egui::Label::new(&path).truncate()).on_hover_text(path);
        });
        let mut enter = None;
        let zone = Frame::new().fill(pal().card).corner_radius(6).inner_margin(5).show(ui, |ui| {
            ui.set_min_size(vec2(ui.available_width(), height));
            let entries = &self.entries[side];
            if entries.is_empty() {
                ui.weak(if !local && self.pending.is_some() { tr("读取中…", "Loading…") }
                    else if !local && self.error { tr("暂不可用", "Unavailable") } else { tr("空文件夹", "Empty folder") });
            }
            egui::ScrollArea::vertical().max_height(height).auto_shrink([false, false])
                .id_salt((side, &self.local, &self.remote.relative)).show_rows(ui, 23.0, entries.len(), |ui, range| {
                for item in &entries[range] {
                    let dir = item.kind == EntryKind::Directory;
                    let selected = self.selected.as_ref().is_some_and(|s| s.side == side && s.name == item.name);
                    let icon = RichText::new(if dir { ic::FOLDER } else { ic::FILE }.to_string())
                        .font(FontId::new(15.0, FontFamily::Name(ICONS.into())))
                        .color(if dir { pal().accent } else { pal().text2 });
                    let row = ui.add_enabled(idle, egui::Button::selectable(selected, (icon, item.name.as_str(), egui::Atom::grow()))
                        .min_size(vec2(ui.available_width(), 23.0)).truncate()
                        .sense(if dir { Sense::click() } else { Sense::click_and_drag() }));
                    if idle && dir && row.clicked() { enter = Some(item.name.clone()); }
                    if idle && !dir {
                        let selection = Selection { side, name: item.name.clone() };
                        if row.clicked() || row.drag_started() { self.selected = Some(selection.clone()); }
                        row.dnd_set_drag_payload(selection);
                        row.on_hover_text(format!("{} · {} B", item.name, item.len));
                    }
                }
            });
        }).response;
        if let Some(name) = enter {
            if local { self.load_local(self.local.join(name)); }
            else { match files::child(&self.remote, &name) {
                Ok(path) => { self.remote = path; self.remote_list(b); }
                Err(e) => self.fail(e),
            } }
        }
        if idle && zone.dnd_hover_payload::<Selection>().is_some_and(|s| s.side != side) {
            ui.painter().rect_stroke(zone.rect, 6, Stroke::new(1.5, pal().accent), StrokeKind::Inside);
            if let Some(item) = zone.dnd_release_payload::<Selection>() { self.transfer(b, (*item).clone()); }
        }
        let label = if local { tr("上传 →", "Upload →") } else { tr("← 下载", "← Download") };
        let selected = self.selected.as_ref().filter(|s| s.side == side);
        if ui.add_enabled(idle && selected.is_some(), egui::Button::new(label)).clicked() && let Some(item) = selected {
            self.transfer(b, item.clone());
        }
    }
}

#[cfg(test)]
#[test]
fn shared_folder_columns_fit_the_smallest_lobby() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let dev = super::tests::test_device(false, Status::Online { path: PathKind::Direct, rtt_ms: 1.0 });
    let peer = dev.id;
    let b = Backend::for_device(dev);
    let entry = |name: &str, kind| Offer { name: name.into(), kind, len: 20, id: 0, modified_ms: 0 };
    let panel = Manager {
        peer, name: "Studio-PC".into(), local: PathBuf::from(r"D:\Work\Downloads"),
        remote: FilePath { relative: "Projects".into() },
        entries: [vec![entry("Documents", EntryKind::Directory), entry("notes.txt", EntryKind::File)],
            vec![entry("Photos", EntryKind::Directory), entry("project.zip", EntryKind::File)]],
        selected: None, picker: None, pending: None, status: String::new(), error: false,
    };
    let mut state = State { picker: None, panel: Some(panel) };
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(720.0, 496.0));
    let mut frame = |time| ctx.run_ui(
        egui::RawInput { screen_rect: Some(screen), time: Some(time), ..Default::default() },
        |_| { assert!(state.show(&ctx, &b).is_none()); },
    );
    frame(0.0);
    frame(0.5);
    let output = frame(1.0);
    let rect = |label: &str| output.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
        _ => None,
    }).unwrap_or_else(|| panic!("missing {label}"));
    assert!(rect("notes.txt").right() < rect("project.zip").left());
    assert!((rect("Documents").left() - rect("notes.txt").left()).abs() < 3.0);
    for button in [tr("上传 →", "Upload →"), tr("← 下载", "← Download"), tr("关闭", "Close")] {
        assert!(screen.contains_rect(rect(button)), "{button} clipped");
    }
}
