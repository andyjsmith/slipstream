//! Everything the viewer draws itself: the connect page, questions, and the bar above the desktop.

use crate::{layout::{self, Area as Place}, prefs::Prefs, saved::Saved};
use slip_client::{hosts::{readable, Hosts}, link::{Answer, Transfer}, print::To, usb::Local};
use egui::{vec2, Align, Align2, Area, Color32, ComboBox, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order, Rect, RichText, Stroke, TextEdit, Ui};
use slip_proto::{Accepts, Fit, Mode, StreamInfo, Warning, NO_LIMIT};
use std::path::PathBuf;

pub const ACCENT: Color32 = Color32::from_rgb(56, 132, 255);
const BACK: Color32 = Color32::from_rgb(18, 20, 26);
const CARD: Color32 = Color32::from_rgb(28, 31, 40);
const EDGE: Color32 = Color32::from_rgb(52, 57, 72);
const FIELD: Color32 = Color32::from_rgb(20, 22, 30);
const TEXT: Color32 = Color32::from_rgb(226, 230, 240);
const DIM: Color32 = Color32::from_rgb(146, 153, 172);
const CARE: Color32 = Color32::from_rgb(255, 190, 76);
const BAD: Color32 = Color32::from_rgb(255, 122, 112);
pub const BAR: f32 = 34.0;
/// Transfers that are done sooner are not worth a look.
pub const SHORT: std::time::Duration = std::time::Duration::from_millis(400);

/// What the person wants.
#[derive(Debug)]
pub enum Act {
    Connect,
    Cancel,
    Answer(Answer),
    Changed,
    FullScreen,
    AllDisplays,
    Minimize,
    CtrlAltDel,
    Forget(String),
    /// Choose a connection file.
    Open,
    /// Save the settings to the open file, or as those that every connection starts with.
    Save,
    /// Save the connection to a file that is still to be chosen.
    SaveAs,
    /// Back to the person's own settings.
    CloseFile,
    /// Look for USB devices.
    ListUsb,
    /// Attach these USB devices, and no others.
    Usb,
    /// Look for cameras.
    ListCameras,
    /// Choose files to send.
    SendFiles,
    StopTransfer(u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Display,
    Devices,
    Usb,
}

pub enum Page {
    Connect,
    Busy(String),
    Trust { fingerprint: [u8; 32], changed: bool },
    Login { wrong: Option<String> },
    /// Shared until someone ended it on purpose.
    Ask(String),
    Lost,
    Desktop,
}

/// What the window is like at the moment.
pub struct View {
    pub full: bool,
    /// Every display's place, and the one the main window is on.
    pub displays: Vec<Place>,
    /// How many pixels each has for one step of its place.
    pub steps: Vec<f64>,
    pub here: usize,
    pub display_hz: u32,
}

pub struct Screen {
    pub page: Page,
    /// The settings of this connection, or of the next one.
    pub prefs: Prefs,
    /// Those that every connection without a file starts with.
    pub own: Prefs,
    pub hosts: Hosts,
    pub address: String,
    pub user: String,
    pub password: String,
    /// Accounts whose password the system keeps, and whether the current one is to be among them.
    pub saved: Saved,
    pub save: bool,
    /// The connection file in use, and the settings it has.
    pub file: Option<(PathBuf, Prefs)>,
    /// What that file shares and the person's own settings do not.
    pub file_shares: Vec<&'static str>,
    /// Shown on the connect page.
    pub error: Option<String>,
    pub info: Option<StreamInfo>,
    pub speed: String,
    /// Whether this computer's GPU can decode. None if nobody knows yet.
    pub hardware: Option<bool>,
    pub settings: bool,
    /// The part of the settings to show, and whether with the rarely needed ones.
    tab: Tab,
    advanced: bool,
    /// Devices that the host can use.
    pub accepts: Accepts,
    /// What the host says makes the desktop slow or awkward, and whether the person is reading that.
    pub warnings: Vec<Warning>,
    pub reading: bool,
    /// A program there records from the microphone.
    pub recording: bool,
    /// And one films with the camera.
    pub filming: bool,
    /// The cameras here. None while nobody has looked.
    pub cameras: Option<Vec<String>>,
    /// USB devices that can be attached, or why there are none. None while nobody has looked.
    pub usb: Option<Result<Vec<Local>, String>>,
    /// The buses of those that are attached, or about to be.
    pub attached: Vec<String>,
    /// Shown for a moment.
    pub notice: Option<(String, std::time::Instant)>,
    /// In full screen the bar shows only while the mouse is at the top.
    pub bar: bool,
    pub pinned: bool,
    /// The field to put the cursor in when the page appears.
    focus: bool,
    /// Files on their way, and since when.
    pub transfers: Vec<(Transfer, std::time::Instant)>,
    /// Someone holds files over the window.
    pub dragging: bool,
    /// Where the controls are; the rest belongs to the desktop.
    pub areas: Vec<Rect>,
    /// Height the picture must leave free.
    pub top: f32,
}

pub fn style(ctx: &Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        (v.window_fill, v.panel_fill, v.extreme_bg_color) = (CARD, BACK, FIELD);
        v.window_stroke = Stroke::new(1.0, EDGE);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        let round = CornerRadius::same(6);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
            w.corner_radius = round;
        }
        (v.widgets.inactive.weak_bg_fill, v.widgets.inactive.bg_fill) = (Color32::from_rgb(42, 47, 61), Color32::from_rgb(52, 58, 75));
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(56, 63, 82);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.interaction.selectable_labels = false;
    });
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(ACCENT).min_size(vec2(96.0, 32.0))
}

fn plain(text: &str) -> egui::Button<'_> {
    egui::Button::new(text).min_size(vec2(80.0, 32.0))
}

fn card<R>(ctx: &Context, id: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    Area::new(Id::unique(id)).order(Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        let shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(110) };
        Frame::new().fill(CARD).stroke(Stroke::new(1.0, EDGE)).corner_radius(10).inner_margin(Margin::same(22)).shadow(shadow).show(ui, |ui| {
            ui.set_width(width.min(ctx.content_rect().width() - 60.0));
            add(ui)
        }).inner
    }).inner
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(19.0).strong().color(Color32::WHITE));
}

fn field(ui: &mut Ui, label: &str, text: &mut String, hint: &str, secret: bool) -> egui::Response {
    ui.label(RichText::new(label).size(12.0).color(DIM));
    let e = TextEdit::singleline(text).password(secret).hint_text(hint).margin(Margin::symmetric(10, 7)).desired_width(f32::INFINITY);
    let r = ui.add(e);
    ui.add_space(4.0);
    r
}

/// A small map of the displays. A click takes one in or leaves it out.
fn display_map(ui: &mut Ui, view: &View, most: usize, skip: &mut Vec<String>) {
    let all = &view.displays;
    let used = layout::chosen(all, skip, view.here, most);
    let size = |i: usize| (all[i].w as f32 / view.steps[i] as f32, all[i].h as f32 / view.steps[i] as f32);
    let (x0, y0) = (all.iter().map(|d| d.x).min().unwrap_or(0), all.iter().map(|d| d.y).min().unwrap_or(0));
    let far = |i: usize| vec2((all[i].x - x0) as f32 + size(i).0, (all[i].y - y0) as f32 + size(i).1);
    let end = (0..all.len()).map(far).fold(vec2(1.0, 1.0), |a, b| a.max(b));
    let (wide, high) = (end.x, end.y);
    let k = ((ui.available_width() - 16.0) / wide).min(110.0 / high);
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), high * k + 16.0), egui::Sense::hover());
    ui.painter().rect_filled(space, 6.0, FIELD);
    let corner = space.center() - vec2(wide, high) * k / 2.0;
    for (i, d) in all.iter().enumerate() {
        let at = Rect::from_min_size(corner + vec2((d.x - x0) as f32, (d.y - y0) as f32) * k, vec2(size(i).0, size(i).1) * k).shrink(2.0);
        let on = used.contains(&i);
        let r = ui.interact(at, ui.scope_id().with(("display", i)), egui::Sense::click());
        let fill = match (on, r.hovered()) {
            (true, false) => ACCENT,
            (true, true) => Color32::from_rgb(84, 152, 255),
            (false, false) => CARD,
            (false, true) => Color32::from_rgb(42, 47, 61),
        };
        ui.painter().rect(at, 4.0, fill, Stroke::new(1.0, if on { ACCENT } else { EDGE }), egui::StrokeKind::Inside);
        let ink = if on { Color32::WHITE } else { DIM };
        let text = |up: f32, t: String, size: f32| ui.painter().with_clip_rect(at).text(at.center() + vec2(0.0, up), Align2::CENTER_CENTER, t, egui::FontId::proportional(size), ink);
        if at.height() > 34.0 {
            text(-6.0, format!("{}", i + 1), 16.0);
            text(10.0, format!("{}×{}", d.w, d.h), 9.5);
        } else {
            text(0.0, format!("{}", i + 1), 14.0);
        }
        let name = layout::name(d);
        let full = !on && used.len() >= most;
        let r = r.on_hover_text(match on {
            _ if full => format!("This desktop can have {most} screens; leave another display out first"),
            true if used.len() == 1 => "At least one display is needed".into(),
            true => "Used in full screen. Click to leave it out".into(),
            false => "Left out. Click to use it in full screen".into(),
        });
        if r.clicked() && on && used.len() > 1 {
            skip.push(name);
        } else if r.clicked() && !on && !full {
            skip.retain(|s| *s != name);
        }
    }
}

const STORE: &str = if cfg!(windows) {
    "In the Windows Credential Manager, once the login has worked"
} else if cfg!(target_os = "macos") {
    "In your keychain, once the login has worked"
} else {
    "In your keyring or wallet, once the login has worked"
};
const FILE: &str = "Save the address, user name, and settings to a file that connects when you open it. The password is not in it";

/// A line of the settings: what it is on the left, and the control on the right.
fn line<R>(ui: &mut Ui, what: &str, about: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r = ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
        let r = add(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let l = ui.add(egui::Label::new(what).truncate());
            if !about.is_empty() {
                l.on_hover_text(about);
            }
        });
        r
    });
    r.inner
}

fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> egui::Response {
    let (at, mut r) = ui.allocate_exact_size(vec2(34.0, 18.0), egui::Sense::click());
    if r.clicked() {
        *on ^= true;
        r.mark_changed();
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, name));
    let way = ui.ctx().animate_bool_with_time(r.id, *on, 0.1);
    let fill = match (*on, r.hovered()) {
        (true, false) => ACCENT,
        (true, true) => Color32::from_rgb(84, 152, 255),
        (false, false) => Color32::from_rgb(74, 80, 100),
        (false, true) => Color32::from_rgb(92, 99, 122),
    };
    ui.painter().rect_filled(at, 9.0, fill);
    if r.has_focus() {
        ui.painter().rect_stroke(at.expand(2.0), 11.0, Stroke::new(1.0, TEXT), egui::StrokeKind::Outside);
    }
    let x = egui::lerp(at.left() + 9.0..=at.right() - 9.0, way);
    ui.painter().circle_filled(egui::pos2(x, at.center().y), 7.0, TEXT);
    r
}

fn choice<T: PartialEq + Copy>(ui: &mut Ui, what: &str, about: &str, now: &mut T, all: impl IntoIterator<Item = T>, name: impl Fn(T) -> String) {
    line(ui, what, about, |ui| {
        ComboBox::from_id_salt(what).width(160.0).selected_text(name(*now)).show_ui(ui, |ui| {
            all.into_iter().for_each(|t| drop(ui.selectable_value(now, t, name(t))));
        });
    });
}

fn sorted(mut all: Vec<u32>) -> Vec<u32> {
    all.sort_unstable();
    all.dedup();
    all
}

/// Buttons at the right end of a card. The first one is the one Enter means.
fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    // Without a height of its own, the row would take all there is and push away what follows.
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), add);
}

impl Screen {
    pub fn new(prefs: Prefs, hosts: Hosts) -> Self {
        let last = hosts.0.first().cloned();
        let mut s = Self {
            page: Page::Connect, own: prefs.clone(), prefs,
            address: last.as_ref().map(|h| h.address.clone()).unwrap_or_default(),
            user: last.map(|h| h.user).unwrap_or_default(),
            hosts, password: String::new(), saved: Saved::load(), save: false, file: None, file_shares: vec![], error: None, info: None, speed: String::new(), hardware: None,
            settings: false, tab: Tab::Display, advanced: false, accepts: Accepts::default(), warnings: vec![], reading: false, recording: false, filming: false, cameras: None, usb: None, attached: vec![], notice: None, transfers: vec![], dragging: false, bar: false, pinned: false, focus: true, areas: vec![], top: 0.0,
        };
        s.save = s.is_saved();
        s
    }

    /// Whether the system keeps the password of the account in the fields.
    pub fn is_saved(&self) -> bool {
        self.saved.has(&self.address, &self.user)
    }

    /// Fills in another account.
    pub fn account(&mut self, address: String, user: String) {
        (self.address, self.user) = (address, user);
        self.password.clear();
        self.save = self.is_saved();
    }

    fn file_name(&self) -> Option<String> {
        self.file.as_ref().map(|(p, _)| p.file_stem().unwrap_or(p.as_os_str()).to_string_lossy().into_owned())
    }

    pub fn go(&mut self, page: Page) {
        (self.page, self.focus, self.settings, self.reading) = (page, true, false, false);
    }

    pub fn desktop(&self) -> bool {
        matches!(self.page, Page::Desktop)
    }

    pub fn show(&mut self, ui: &mut Ui, view: &View) -> Vec<Act> {
        let ctx = ui.ctx().clone();
        let mut acts = vec![];
        self.areas.clear();
        self.top = 0.0;
        if !self.settings {
            // They are looked for again the next time.
            self.cameras = None;
        }
        // The desktop stays visible behind questions about it.
        if self.info.is_some() {
            self.bar(ui, view, &mut acts);
            if !self.desktop() {
                ui.painter().rect_filled(ctx.content_rect(), 0.0, Color32::from_black_alpha(140));
            }
        } else {
            ui.painter().rect_filled(ctx.content_rect(), 0.0, BACK);
        }
        self.news(&ctx, &mut acts);
        let first = std::mem::take(&mut self.focus);
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        match &mut self.page {
            Page::Desktop => {}
            Page::Connect if self.settings => self.own_settings(&ctx, view, escape, &mut acts),
            Page::Connect => self.connect_page(&ctx, first, enter, &mut acts),
            Page::Busy(what) => card(&ctx, "busy", 340.0, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(22.0).color(ACCENT));
                    ui.label(RichText::new(what.as_str()).size(15.0));
                });
                buttons(ui, |ui| {
                    if ui.add(plain("Cancel")).clicked() || escape {
                        acts.push(Act::Cancel);
                    }
                });
            }),
            Page::Lost => card(&ctx, "lost", 340.0, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(22.0).color(ACCENT));
                    ui.label(RichText::new("Connection lost. Connecting again...").size(15.0));
                });
                buttons(ui, |ui| {
                    if ui.add(plain("Disconnect")).clicked() {
                        acts.push(Act::Cancel);
                    }
                });
            }),
            Page::Ask(what) => card(&ctx, "ask", 380.0, |ui| {
                title(ui, "Disconnected");
                ui.label(what.as_str());
                buttons(ui, |ui| {
                    if ui.add(primary("Connect again")).clicked() || enter {
                        acts.push(Act::Answer(Answer::Again));
                    }
                    if ui.add(plain("Close")).clicked() || escape {
                        acts.push(Act::Cancel);
                    }
                });
            }),
            Page::Trust { fingerprint, changed } => card(&ctx, "trust", 440.0, |ui| {
                if *changed {
                    title(ui, "This is not the same computer as before");
                    ui.label(RichText::new(format!(
                        "{} identifies itself differently than last time. That is normal if it was set up anew. Otherwise somebody \
                         may be in between, who would learn your password.", self.address,
                    )).color(BAD));
                } else {
                    title(ui, "First time here");
                    ui.label(format!("{} has not been used from this computer before. On it, \"slip-host --show-key\", run as administrator or with sudo, shows the same identity:", self.address));
                }
                if !self.file_shares.is_empty() {
                    ui.label(RichText::new(format!("The connection file lets it use this computer's devices: {}.", self.file_shares.join(", "))).color(BAD));
                }
                ui.add_space(4.0);
                Frame::new().fill(FIELD).corner_radius(6).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(readable(fingerprint)).monospace().size(12.0));
                });
                buttons(ui, |ui| {
                    let go = if *changed { plain("Trust the new one") } else { primary("Connect") };
                    if ui.add(go).clicked() || (enter && !*changed) {
                        acts.push(Act::Answer(Answer::Trust));
                    }
                    if ui.add(plain("Cancel")).clicked() || escape {
                        acts.push(Act::Cancel);
                    }
                });
            }),
            Page::Login { wrong } => {
                let wrong = wrong.clone();
                card(&ctx, "login", 340.0, |ui| {
                    title(ui, "Log in");
                    ui.label(RichText::new(format!("with an account on {}", self.address)).color(DIM));
                    if let Some(w) = wrong {
                        ui.label(RichText::new(w).color(BAD));
                    }
                    ui.add_space(4.0);
                    let u = field(ui, "User name", &mut self.user, "", false);
                    let p = field(ui, "Password", &mut self.password, "", true);
                    ui.checkbox(&mut self.save, "Save password").on_hover_text(STORE);
                    if first {
                        if self.user.is_empty() { u.request_focus() } else { p.request_focus() }
                    }
                    buttons(ui, |ui| {
                        let ready = !self.user.is_empty() && !self.password.is_empty();
                        if ui.add_enabled(ready, primary("Log in")).clicked() || (ready && enter) {
                            let password = std::mem::take(&mut self.password);
                            acts.push(Act::Answer(Answer::Login { user: self.user.clone(), password }));
                        }
                        if ui.add(plain("Cancel")).clicked() || escape {
                            acts.push(Act::Cancel);
                        }
                    });
                });
            }
        }
        acts
    }

    fn connect_page(&mut self, ctx: &Context, first: bool, enter: bool, acts: &mut Vec<Act>) {
        card(ctx, "connect", 380.0, |ui| {
            ui.horizontal(|ui| {
                logo(ui, 26.0);
                title(ui, "Slipstream");
            });
            ui.add_space(6.0);
            if let Some(e) = &self.error {
                Frame::new().fill(Color32::from_rgb(58, 30, 32)).corner_radius(6).inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(e).color(Color32::from_rgb(255, 178, 170)));
                });
                ui.add_space(4.0);
            }
            if let Some(name) = self.file_name() {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(format!("With the settings of {name}")).color(DIM)).truncate());
                    if ui.add(egui::Button::new(RichText::new("🗙").color(DIM)).frame(false)).on_hover_text("Use your own settings").clicked() {
                        acts.push(Act::CloseFile);
                    }
                });
            }
            let before = self.is_saved();
            let a = field(ui, "Computer", &mut self.address, "name or address", false);
            if a.changed() {
                if let Some(k) = self.hosts.nearest(&self.address) {
                    self.user = k.user.clone();
                }
            }
            let u = field(ui, "User name", &mut self.user, "account on that computer", false);
            let saved = self.is_saved();
            if saved != before {
                self.save = saved;
            }
            let p = field(ui, "Password", &mut self.password, if saved && self.save { "saved" } else { "" }, true);
            ui.checkbox(&mut self.save, "Save password").on_hover_text(STORE);
            if first {
                if self.address.is_empty() { a.request_focus() } else if self.user.is_empty() { u.request_focus() } else { p.request_focus() }
            }
            buttons(ui, |ui| {
                let ready = !self.address.trim().is_empty();
                if ui.add_enabled(ready, primary("Connect")).clicked() || (ready && enter) {
                    acts.push(Act::Connect);
                }
                let c = ui.checkbox(&mut self.prefs.full_screen, "Full screen");
                if c.changed() {
                    acts.push(Act::Changed);
                }
            });
            ui.add_space(4.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Open connection...").on_hover_text("Fill this in from a connection file").clicked() {
                    acts.push(Act::Open);
                }
                if ui.add_enabled(!self.address.trim().is_empty(), egui::Button::new("Save connection...")).on_hover_text(FILE).clicked() {
                    acts.push(Act::SaveAs);
                }
                if ui.button("Settings...").on_hover_text("What every connection starts with").clicked() {
                    self.settings = true;
                }
            });
            if !self.hosts.0.is_empty() {
                ui.add_space(4.0);
                ui.separator();
                ui.label(RichText::new("Recent").size(12.0).color(DIM));
                let mut taken = None;
                egui::ScrollArea::vertical().max_height(150.0).min_scrolled_height(150.0).show(ui, |ui| {
                    for k in &self.hosts.0 {
                        ui.horizontal(|ui| {
                            let wide = ui.available_width() - 34.0;
                            let text = if k.user.is_empty() { k.address.clone() } else { format!("{}   {}", k.address, k.user) };
                            let b = egui::Button::new(text).frame(false).min_size(vec2(wide, 24.0)).right_text("");
                            if ui.add(b).clicked() {
                                taken = Some(k.clone());
                            }
                            if ui.add(egui::Button::new(RichText::new("🗙").color(DIM)).frame(false)).on_hover_text("Forget this computer").clicked() {
                                acts.push(Act::Forget(k.address.clone()));
                            }
                        });
                    }
                });
                if let Some(k) = taken {
                    self.account(k.address, k.user);
                    acts.push(Act::CloseFile);
                    self.focus = true;
                }
            }
        });
    }

    /// The settings without a desktop.
    fn own_settings(&mut self, ctx: &Context, view: &View, escape: bool, acts: &mut Vec<Act>) {
        card(ctx, "own settings", 380.0, |ui| {
            title(ui, "Settings");
            let about = match self.file_name() {
                Some(name) => format!("For connections with {name}"),
                None => "Every connection starts with these. Changes that you make while connected last until you disconnect.".into(),
            };
            ui.label(RichText::new(about).size(12.0).color(DIM));
            ui.add_space(4.0);
            self.settings_page(ui, view, acts);
            buttons(ui, |ui| {
                // A list that is open closes first.
                if ui.add(primary("Done")).clicked() || escape && !egui::Popup::is_any_open(ui.ctx()) {
                    (self.settings, self.focus) = (false, true);
                }
            });
        });
    }

    fn bar(&mut self, ui: &mut Ui, view: &View, acts: &mut Vec<Act>) {
        let ctx = ui.ctx().clone();
        let host = self.info.as_ref().map(|i| i.host.clone()).unwrap_or_default();
        let screens = self.info.as_ref().map_or(1, |i| i.max_screens);
        if !view.full {
            let frame = Frame::new().fill(CARD).inner_margin(Margin::symmetric(10, 0));
            let r = egui::Panel::top("bar").exact_size(BAR).show_separator_line(false).frame(frame).show(ui, |ui| {
                ui.horizontal_centered(|ui| self.bar_contents(ui, view, &host, screens, acts))
            });
            self.top = BAR;
            self.areas.push(r.response.rect);
        } else {
            let shown = ctx.animate_bool_with_time(Id::unique("bar down"), self.bar || self.pinned || self.settings || self.reading, 0.12);
            if shown > 0.0 {
                let wide = 760f32.min(ctx.content_rect().width());
                let r = Area::new(Id::unique("full bar")).order(Order::Foreground).anchor(Align2::CENTER_TOP, vec2(0.0, (shown - 1.0) * (BAR + 4.0))).show(&ctx, |ui| {
                    let round = CornerRadius { sw: 10, se: 10, ..CornerRadius::ZERO };
                    Frame::new().fill(CARD).stroke(Stroke::new(1.0, EDGE)).corner_radius(round).inner_margin(Margin::symmetric(12, 0)).show(ui, |ui| {
                        ui.set_width(wide - 24.0);
                        ui.set_height(BAR);
                        ui.horizontal_centered(|ui| self.bar_contents(ui, view, &host, screens, acts));
                    });
                });
                self.areas.push(r.response.rect);
            }
        }
        if self.settings || self.reading {
            let id = if self.settings { "settings" } else { "warnings" };
            let r = Area::new(Id::unique(id)).order(Order::Foreground)
                .anchor(if view.full { Align2::CENTER_TOP } else { Align2::RIGHT_TOP }, vec2(if view.full { 150.0 } else { -8.0 }, BAR + 6.0))
                .show(&ctx, |ui| {
                    Frame::new().fill(CARD).stroke(Stroke::new(1.0, EDGE)).corner_radius(8).inner_margin(Margin::same(14)).show(ui, |ui| {
                        if self.settings {
                            ui.set_width(310.0);
                            self.settings_page(ui, view, acts);
                        } else {
                            ui.set_width(380.0);
                            self.warnings_page(ui);
                        }
                    });
                });
            self.areas.push(r.response.rect.expand(4.0));
            // An open list may reach out of its page.
            if egui::Popup::is_any_open(&ctx) {
                self.areas.push(ctx.content_rect());
            }
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                (self.settings, self.reading) = (false, false);
            }
        }
    }

    fn warnings_page(&self, ui: &mut Ui) {
        ui.label(RichText::new("Settings on the host slow this desktop down or limit it").strong());
        egui::ScrollArea::vertical().max_height(360.0).min_scrolled_height(360.0).show(ui, |ui| {
            for w in &self.warnings {
                ui.separator();
                ui.label(&w.text);
                if w.fix.is_empty() {
                    continue;
                }
                ui.label(RichText::new("To change it, run this on the host:").size(12.0).color(DIM));
                Frame::new().fill(FIELD).corner_radius(6).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(w.fix.clone());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(RichText::new(&w.fix).monospace().size(12.0)).truncate());
                        });
                    });
                });
            }
        });
    }

    fn bar_contents(&mut self, ui: &mut Ui, view: &View, host: &str, screens: u32, acts: &mut Vec<Act>) {
        let tool = |ui: &mut Ui, icon: &str, on: bool, about: &str| {
            let text = RichText::new(icon).size(15.0).color(if on { ACCENT } else { TEXT });
            ui.add(egui::Button::new(text).frame_when_inactive(false).min_size(vec2(30.0, 26.0))).on_hover_text(about).clicked()
        };
        if view.full {
            if tool(ui, "📌", self.pinned, "Keep this bar open") {
                self.pinned ^= true;
            }
        } else {
            logo(ui, 16.0);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if tool(ui, "🗙", false, "Disconnect") {
                acts.push(Act::Cancel);
            }
            if tool(ui, if view.full { "🗗" } else { "🗖" }, false, "Full screen on and off (Ctrl+Alt+Enter)") {
                acts.push(Act::FullScreen);
            }
            if self.recording {
                ui.label(RichText::new("🎤").size(15.0).color(BAD)).on_hover_text("A program on the remote desktop is recording from your microphone");
            }
            if self.filming {
                ui.label(RichText::new("📷").size(15.0).color(BAD)).on_hover_text("A program on the remote desktop is filming with your camera");
            }
            if view.full && tool(ui, "🗕", false, "Minimize") {
                acts.push(Act::Minimize);
            }
            if view.displays.len() > 1 && screens > 1 && tool(ui, "🖵", self.prefs.all_displays, "Use several displays in full screen; the settings say which") {
                acts.push(Act::AllDisplays);
            }
            if tool(ui, "⚙", self.settings, "Settings (Ctrl+Alt+M)") {
                (self.settings, self.reading) = (!self.settings, false);
            }
            if !self.warnings.is_empty() {
                let icon = egui::Button::new(RichText::new("⚠").size(15.0).color(CARE)).frame_when_inactive(false).min_size(vec2(30.0, 26.0));
                if ui.add(icon).on_hover_text("Settings on the host slow this desktop down or limit it. Click to read more").clicked() {
                    (self.reading, self.settings) = (!self.reading, false);
                }
            }
            if ui.add(egui::Button::new(RichText::new("Ctrl+Alt+Del").size(12.0)).frame_when_inactive(false)).on_hover_text("Press these keys on the remote desktop").clicked() {
                acts.push(Act::CtrlAltDel);
            }
            // What is left over; a long name must not run into the buttons.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(egui::Label::new(RichText::new(host).strong()).truncate());
                ui.add(egui::Label::new(RichText::new(&self.speed).size(12.0).color(DIM)).truncate());
            });
        });
    }

    fn settings_page(&mut self, ui: &mut Ui, view: &View, acts: &mut Vec<Act>) {
        let before = self.prefs.clone();
        let usb = match self.attached.len() {
            0 => "USB".into(),
            n => format!("USB ({n})"),
        };
        let all = [(Tab::Display, "Display"), (Tab::Devices, "Devices"), (Tab::Usb, &usb)];
        // USB devices are attached to a desktop, and not a setting.
        let all = if self.info.is_some() { &all[..] } else { &all[..2] };
        if all.iter().all(|t| t.0 != self.tab) {
            self.tab = Tab::Display;
        }
        ui.columns(all.len(), |ui| {
            for (ui, &(tab, name)) in ui.iter_mut().zip(all) {
                let on = self.tab == tab;
                let text = RichText::new(name).color(if on { TEXT } else { DIM });
                let r = ui.add_sized(vec2(ui.available_width(), 26.0), egui::Button::new(if on { text.strong() } else { text }).frame_when_inactive(false));
                if on {
                    let b = r.rect;
                    ui.painter().rect_filled(Rect::from_min_max(egui::pos2(b.left(), b.bottom() + 2.0), egui::pos2(b.right(), b.bottom() + 4.0)), 1.0, ACCENT);
                }
                if r.clicked() {
                    self.tab = tab;
                }
            }
        });
        ui.separator();
        ui.spacing_mut().item_spacing.y = 6.0;
        match self.tab {
            Tab::Display => self.display(ui, view),
            Tab::Devices => self.devices(ui, acts),
            Tab::Usb => self.usb_devices(ui, acts),
        }
        if let (Some(name), Some((_, kept))) = (self.file_name(), &self.file) {
            ui.separator();
            let changed = *kept != self.prefs;
            line(ui, &format!("Settings of {name}"), "", |ui| {
                if ui.add_enabled(changed, egui::Button::new("Save changes")).on_hover_text("Save these settings to the connection file").clicked() {
                    acts.push(Act::Save);
                }
            });
        } else if self.info.is_some() {
            ui.separator();
            let changed = self.own != self.prefs;
            line(ui, "Only for this connection", "Changes last until you disconnect", |ui| {
                if ui.add_enabled(changed, egui::Button::new("Always use these")).on_hover_text("Start every connection with these settings").clicked() {
                    acts.push(Act::Save);
                }
            });
        }
        if self.prefs != before {
            acts.push(Act::Changed);
        }
    }

    fn display(&mut self, ui: &mut Ui, view: &View) {
        let max = self.info.as_ref().map_or(0, |i| i.max_fps);
        let s = &mut self.prefs.settings;
        choice(ui, "Optimize for", "", &mut s.mode, Mode::ALL, |m| match m {
            Mode::Speed => "Highest frame rate",
            Mode::LowCpu => "Low CPU use",
            Mode::LowBandwidth => "Low bandwidth",
        }.into());
        let about = "Automatic keeps the resolution of computers with real monitors, and fits others to this window";
        choice(ui, "Desktop size", about, &mut s.fit, Fit::ALL, |f| match f {
            Fit::Auto => "Automatic",
            Fit::Viewer => "Always resize",
            Fit::Host => "Never resize",
        }.into());
        let mut rates = vec![0, 30, 60, 90, 120, 144, 165, 240, view.display_hz, s.fps];
        rates.retain(|r| *r != 1 && (max == 0 || *r <= max || *r == s.fps));
        choice(ui, "Frame rate", "", &mut s.fps, sorted(rates), |r| match r {
            0 => "As fast as possible".into(),
            r if r == view.display_hz => format!("{r} FPS (this display)"),
            r => format!("{r} FPS"),
        });
        let now = self.prefs.scale;
        choice(ui, "Text size", "", &mut self.prefs.scale, sorted(vec![0, 1, 100, 125, 150, 175, 200, 250, 300, now]), |p| match p {
            0 => "Like this display".into(),
            1 => "Set on the desktop".into(),
            p => format!("{p}%"),
        });
        let why_not = if self.info.as_ref().is_some_and(|i| i.max_screens < 2) {
            Some("This desktop can only have one screen")
        } else if view.displays.len() < 2 {
            Some("This computer has only one display")
        } else {
            None
        };
        ui.add_enabled_ui(why_not.is_none(), |ui| {
            line(ui, "Use all displays", "In full screen. A map shows which ones, and you can leave some out", |ui| {
                switch(ui, &mut self.prefs.all_displays, "Use all displays").on_disabled_hover_text(why_not.unwrap_or_default());
            });
        });
        if why_not.is_none() && self.prefs.all_displays {
            let most = self.info.as_ref().map_or(slip_proto::MAX_SCREENS, |i| i.max_screens as usize).min(slip_proto::MAX_SCREENS);
            display_map(ui, view, most, &mut self.prefs.skip_displays);
        }
        let can = self.hardware != Some(false);
        ui.add_enabled_ui(can, |ui| {
            line(ui, "Hardware decoding", "The graphics card decodes the video, which is faster and takes less CPU time", |ui| {
                // What was chosen stays, in case that another computer opens the same connection file.
                let mut on = can && self.prefs.hardware;
                if switch(ui, &mut on, "Hardware decoding").on_disabled_hover_text("This computer's graphics card or its driver cannot decode the video").changed() {
                    self.prefs.hardware = on;
                }
            });
        });
        ui.separator();
        let arrow = if self.advanced { "⏷" } else { "⏵" };
        if ui.add(egui::Button::new(format!("{arrow}  Advanced")).frame(false)).clicked() {
            self.advanced ^= true;
        }
        if !self.advanced {
            return;
        }
        let s = &mut self.prefs.settings;
        line(ui, "Quality", "", |ui| {
            ui.spacing_mut().slider_width = 115.0;
            ui.add(egui::Slider::new(&mut s.quality, 1..=100));
        });
        let now = s.bitrate_mbps;
        choice(ui, "Bandwidth", "", &mut s.bitrate_mbps, sorted(vec![0, 5, 10, 25, 50, 100, 200, 500, NO_LIMIT, now]), |m| match m {
            0 => "Automatic".into(),
            NO_LIMIT => "No limit".into(),
            m => format!("{m} Mbps"),
        });
        line(ui, "Sharpen still areas", "Areas that do not change get exact pixels", |ui| switch(ui, &mut s.exact, "Sharpen still areas"));
    }
}

impl Screen {
    /// The part of the settings about sound, input, and this computer's devices.
    fn devices(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        // Hosts differ, so without one there is everything to choose from.
        let there = self.info.is_some();
        let can = if there { self.accepts } else { Accepts { microphone: true, printer: true, camera: true, ..Default::default() } };
        const NO: &str = "This host does not support it";
        line(ui, "Sound", "", |ui| switch(ui, &mut self.prefs.settings.audio, "Sound"));
        ui.add_enabled_ui(can.microphone, |ui| {
            line(ui, "Microphone", "Programs on the remote desktop can record from it. A red microphone in the bar shows when one does", |ui| {
                switch(ui, &mut self.prefs.microphone, "Microphone").on_disabled_hover_text(NO)
            });
        });
        self.camera(ui, can.camera, acts);
        let about = "Text, images, and files of up to 512 MB together. They are sent as soon as they are copied";
        line(ui, "Clipboard", about, |ui| switch(ui, &mut self.prefs.clipboard, "Clipboard"));
        let about = "When a program there hides the pointer, a click locks the mouse. Ctrl+Alt+G locks and frees it at any time";
        line(ui, "Lock mouse in games", about, |ui| switch(ui, &mut self.prefs.games, "Lock mouse in games"));
        ui.add_enabled_ui(can.printer, |ui| {
            let about = if can.printer { "For documents that programs there print on the printer \"Slipstream\"" } else { NO };
            choice(ui, "Print here", about, &mut self.prefs.printing, To::ALL, |t| match t {
                To::Nowhere => "Off",
                To::Printer => "On the default printer",
                To::Viewer => "Open as PDF",
            }.into());
        });
        if !there {
            return;
        }
        ui.add_enabled_ui(can.drops, |ui| {
            line(ui, "Files", "They go to the Downloads folder there. You can also drop files on the desktop", |ui| {
                if ui.button("Send files...").on_disabled_hover_text(NO).clicked() {
                    acts.push(Act::SendFiles);
                }
            });
        });
    }

    fn camera(&mut self, ui: &mut Ui, can: bool, acts: &mut Vec<Act>) {
        use slip_client::camera::{ANY, POSSIBLE};
        if self.cameras.is_none() && POSSIBLE {
            acts.push(Act::ListCameras);
            self.cameras = Some(vec![]);
        }
        let all = self.cameras.as_deref().unwrap_or_default();
        let name = |n: &str| match n {
            "" => "Off".to_string(),
            ANY => "On".into(),
            n if all.iter().any(|c| c == n) => n.into(),
            n => format!("{n} (not found)"),
        };
        ui.add_enabled_ui(can && POSSIBLE, |ui| {
            let about = match (POSSIBLE, can) {
                (false, _) => "This does not work on this system yet",
                (_, false) => "This host does not support it",
                _ => "Programs on the remote desktop can film with it. A red camera in the bar shows when one does",
            };
            line(ui, "Camera", about, |ui| {
                let now = &mut self.prefs.camera;
                ComboBox::from_id_salt("camera").width(160.0).truncate().selected_text(name(now)).show_ui(ui, |ui| {
                    let any = (now.as_str() == ANY).then_some(ANY);
                    for c in [""].into_iter().chain(any).chain(all.iter().map(String::as_str)) {
                        if ui.selectable_label(now.as_str() == c, name(c)).clicked() {
                            *now = c.into();
                        }
                    }
                });
            });
        });
    }

    fn usb_devices(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let small = |t: &str| RichText::new(t).size(12.0).color(DIM);
        if !self.accepts.usb {
            ui.label(small("This host does not support USB devices"));
            return;
        }
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Refresh").clicked() || self.usb.is_none() {
                acts.push(Act::ListUsb);
                self.usb.get_or_insert(Ok(vec![]));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.label(small("Attach to the remote computer")));
        });
        let all = match &self.usb {
            Some(Ok(all)) if all.is_empty() => {
                ui.label(small(if cfg!(windows) { "None found" } else { "None. Devices have to be shared with usbipd first" }));
                return;
            }
            Some(Err(why)) => {
                ui.label(small(why));
                return;
            }
            Some(Ok(all)) => all,
            None => return,
        };
        egui::ScrollArea::vertical().id_salt("usb").max_height(260.0).show(ui, |ui| {
            for d in all {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::right_to_left(Align::Center), |ui| {
                    // The scroll bar floats over the edge.
                    ui.add_space(8.0);
                    let mut on = self.attached.contains(&d.bus);
                    let r = switch(ui, &mut on, &d.name);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(&d.name).truncate());
                        let more = if d.shared { "" } else { ", asks for an administrator once" };
                        ui.add(egui::Label::new(small(&format!("Port {}{more}", d.bus))).truncate());
                    });
                    if r.changed() {
                        self.attached.retain(|b| *b != d.bus);
                        if on {
                            self.attached.push(d.bus.clone());
                        }
                        acts.push(Act::Usb);
                    }
                });
            }
        });
    }

    /// News about devices, at the bottom for a few seconds.
    fn news(&mut self, ctx: &Context, acts: &mut Vec<Act>) {
        let mut up = -24.0;
        let long: Vec<_> = self.transfers.iter().filter(|(_, since)| since.elapsed() > SHORT).map(|(t, _)| t.clone()).collect();
        if !long.is_empty() {
            let r = Area::new(Id::unique("transfers")).order(Order::Foreground).anchor(Align2::CENTER_BOTTOM, vec2(0.0, up)).show(ctx, |ui| {
                Frame::new().fill(CARD).stroke(Stroke::new(1.0, EDGE)).corner_radius(8).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                    ui.set_width(380.0);
                    long.iter().for_each(|t| transfer(ui, t, acts));
                });
            });
            up -= r.response.rect.height() + 8.0;
            self.areas.push(r.response.rect);
        }
        if self.dragging && self.desktop() {
            let text = match self.accepts {
                a if !a.drops => "This host does not take files",
                // The agent in a virtual machine decides where they go. Machines take no copied files.
                a if !a.files => "Drop the files to send them",
                _ => "Drop the files to send them to the Downloads folder there",
            };
            Area::new(Id::unique("drop")).order(Order::Foreground).interactable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
                Frame::new().fill(CARD).stroke(Stroke::new(2.0, if self.accepts.drops { ACCENT } else { EDGE })).corner_radius(8).inner_margin(Margin::symmetric(28, 22)).show(ui, |ui| {
                    ui.label(RichText::new(text).size(16.0));
                });
            });
        }
        const STAYS: std::time::Duration = std::time::Duration::from_secs(6);
        let Some((text, since)) = &self.notice else { return };
        let Some(left) = STAYS.checked_sub(since.elapsed()) else {
            self.notice = None;
            return;
        };
        ctx.request_repaint_after(left);
        Area::new(Id::unique("notice")).order(Order::Foreground).interactable(false).anchor(Align2::CENTER_BOTTOM, vec2(0.0, up)).show(ctx, |ui| {
            Frame::new().fill(CARD).stroke(Stroke::new(1.0, EDGE)).corner_radius(8).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(text);
            });
        });
    }
}

/// One transfer, with a button to end it.
fn transfer(ui: &mut Ui, t: &Transfer, acts: &mut Vec<Act>) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(egui::Button::new("🗙").frame_when_inactive(false)).on_hover_text("Cancel").clicked() {
                acts.push(Act::StopTransfer(t.id));
            }
            ui.label(RichText::new(format!("{} of {}", size(t.done), size(t.total))).size(12.0).color(DIM));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(format!("{} {}", if t.sending { "Sending" } else { "Receiving" }, t.name)).truncate());
            });
        });
    });
    ui.add(egui::ProgressBar::new(t.done as f32 / t.total.max(1) as f32).desired_height(6.0).fill(ACCENT));
}

fn size(bytes: u64) -> String {
    match bytes as f64 {
        b if b < 1e6 => format!("{:.0} KB", (b / 1e3).ceil()),
        b if b < 1e9 => format!("{:.0} MB", b / 1e6),
        b => format!("{:.1} GB", b / 1e9),
    }
}

/// The icon, 64 by 64 pixels as RGBA. `packaging/icon.mjs` makes it, and the next one.
pub const ICON: &[u8; 64 * 64 * 4] = include_bytes!("icon.rgba");
/// A simpler one for small sizes, 32 by 32 pixels.
const ICON_SMALL: &[u8; 32 * 32 * 4] = include_bytes!("icon-small.rgba");

/// The icon inside the window.
fn logo(ui: &mut Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let id = egui::Id::unique("logo");
    let all: [egui::TextureHandle; 2] = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| {
        let load = |n, rgba: &[u8]| {
            ui.ctx().load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([n, n], rgba), egui::TextureOptions::LINEAR)
        };
        let all = [load(32, ICON_SMALL), load(64, ICON)];
        ui.data_mut(|d| d.insert_temp(id, all.clone()));
        all
    });
    let texture = &all[usize::from(size * ui.ctx().pixels_per_point() > 40.0)];
    ui.painter().image(texture.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
}
