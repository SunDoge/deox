use super::*;
pub enum Op {
    Open(String),
    Label(String, String),
    Control(u32, String, String),
    Input(u32, String),
}

const _: dx::panel = panel;
#[unsafe(no_mangle)]
unsafe extern "C" fn panel(p: Handle, t: *const u8, n: usize) {
    unsafe { desktop(p).ops.push(Op::Open(string(t, n))) }
}
const _: dx::label = label;
#[unsafe(no_mangle)]
unsafe extern "C" fn label(p: Handle, v: *const u8, n: usize, t: *const u8, m: usize) {
    let value = unsafe { string(v, n) };
    unsafe { desktop(p).ops.push(Op::Label(value, string(t, m))) }
}
const _: dx::control = control;
#[unsafe(no_mangle)]
unsafe extern "C" fn control(p: Handle, id: u32, v: *const u8, n: usize, t: *const u8, m: usize) {
    let value = unsafe { string(v, n) };
    unsafe { desktop(p).ops.push(Op::Control(id, value, string(t, m))) }
}
const _: dx::editor = editor;
#[unsafe(no_mangle)]
unsafe extern "C" fn editor(p: Handle, id: u32, v: *const u8, n: usize) {
    unsafe { desktop(p).ops.push(Op::Input(id, string(v, n))) }
}

const fn ink(v: u32) -> Color {
    Color::Literal(v)
}
const NAV: Color = ink(0x172630);
const MINT: Color = ink(0x67e0be);
const TEAL: Color = ink(0x007b68);
const PALE: Color = ink(0xe0f5ef);
const WHITE: Color = ink(0xffffff);
const LINE: Color = ink(0xdce4e7);
const TEXT: Color = ink(0x192f3c);
const GRAY: Color = ink(0x607481);
const RED: Color = ink(0xb63640);

fn caption(ui: &mut Ui<'_>, s: &str, style: &str) {
    if s.is_empty() {
        return;
    }
    let (size, color, weight) = match style {
        "brand" => (25., WHITE, 750),
        "section" => (11., ink(0x95acba), 700),
        "hint" => (13., ink(0xadc1ca), 400),
        "title" => (25., TEXT, 700),
        "heading" => (18., TEXT, 650),
        "notice" => (13., TEAL, 550),
        "local" => (13., MINT, 500),
        "warning" => (13., RED, 500),
        "logo" => {
            column()
                .size(34., 34.)
                .center()
                .background(MINT)
                .radius(10.)
                .show(ui, |ui| {
                    text(s).font_size(24.).weight(750).color(NAV).show(ui);
                });
            return;
        }
        "success" | "error" => {
            let ok = style == "success";
            row()
                .background(if ok { PALE } else { ink(0xffeaed) })
                .padding([4., 10.])
                .radius(6.)
                .show(ui, |ui| {
                    text(s)
                        .font_size(12.)
                        .weight(650)
                        .color(if ok { TEAL } else { RED })
                        .show(ui);
                });
            return;
        }
        _ => (13., GRAY, 450),
    };
    let title = text(s).font_size(size).weight(weight).color(color);
    if style == "section" {
        column()
            .margin_top(17.)
            .padding([3., 10.])
            .show(ui, |ui| title.show(ui));
    } else if style == "hint" {
        column()
            .padding([4., 10.])
            .show(ui, |ui| title.wrap(true).show(ui));
    } else {
        title.ellipsis(true).show(ui);
    }
}

fn action(ui: &mut Ui<'_>, id: u32, s: &str, style: &str, busy: bool) -> bool {
    let disabled = busy && id != 5;
    if matches!(style, "item" | "active") {
        let active = style == "active";
        let (method, name) = if id < 100 {
            s.split_once("   ").unwrap_or(("", s))
        } else {
            ("•", s)
        };
        return button_base(s)
            .key(id)
            .disabled(disabled)
            .width_full()
            .height(40.)
            .radius(8.)
            .background(if active { ink(0x244743) } else { NAV })
            .hover_background(ink(0x2d4955))
            .align(Align::Center)
            .padding([0., 11.])
            .gap(8.)
            .show_children(ui, |ui| {
                column()
                    .width(if id < 100 { 40. } else { 12. })
                    .show(ui, |ui| {
                        text(method)
                            .color(if method == "POST" {
                                ink(0xffc482)
                            } else {
                                MINT
                            })
                            .font_size(11.)
                            .weight(750)
                            .show(ui);
                    });
                text(name)
                    .color(if active { WHITE } else { ink(0xd4e1e8) })
                    .font_size(14.)
                    .weight(500)
                    .ellipsis(true)
                    .show(ui);
            })
            .response
            .clicked();
    }
    let b = button(s)
        .key(id)
        .disabled(disabled)
        .ghost()
        .height(32.)
        .font_size(13.)
        .weight(600)
        .padding([0., 12.])
        .radius(7.)
        .text_color(GRAY)
        .hover_background(ink(0xecf2f4));
    let b = match style {
        "send" => b
            .width(105.)
            .height(42.)
            .font_size(15.)
            .background(TEAL)
            .text_color(WHITE)
            .hover_background(ink(0x006050)),
        "new" => b
            .width_full()
            .margin_top(16.)
            .height(39.)
            .text_color(WHITE)
            .background(ink(0x2a3e49))
            .hover_background(ink(0x38545e))
            .border(1., ink(0x405561)),
        "method" => b
            .width(104.)
            .height(42.)
            .background(PALE)
            .text_color(TEAL)
            .weight(750),
        "outline" => b.border(1., LINE).text_color(TEXT).background(WHITE),
        "selected" => b.text_color(TEAL).background(PALE),
        "danger" => b.text_color(RED).background(ink(0xffe9e9)),
        _ => b,
    };
    b.show(ui).clicked()
}

fn output(ui: &mut Ui<'_>, app: &App) {
    let pane = app.state.pane;
    let Some(r) = &app.desktop.reply else {
        column().width_full().flex_height().center().show(ui, |ui| {
            caption(
                ui,
                if app.state.busy != 0 {
                    "Waiting for response…"
                } else {
                    "Send a request to see the response."
                },
                "muted",
            );
        });
        return;
    };
    let source = r.text(pane);
    if source.is_empty() {
        caption(ui, "Empty response", "muted");
        return;
    }
    let code = |s: &str| {
        text(s.to_owned())
            .font_family("DejaVu Sans Mono")
            .font_size(13.)
            .line_height(21.)
    };
    scroll()
        .key((app.desktop.revision, pane))
        .flex_height()
        .min_height(0.)
        .width_full()
        .background(ink(0xf6f9fa))
        .radius(8.)
        .show_content(ui, column().width_full().padding(14.), |ui| {
            let mut budget = 65536;
            for (i, line) in source.lines().enumerate() {
                if i >= 600 || line.len() > budget {
                    caption(
                        ui,
                        "Preview limit reached. Copy to get the full text.",
                        "muted",
                    );
                    break;
                }
                budget -= line.len();
                row().width_full().align(Align::Start).show(ui, |ui| {
                    column().width(39.).shrink(0.).show(ui, |ui| {
                        code(&format!("{:>3}", i + 1)).color(ink(0x92a4ad)).show(ui)
                    });
                    let mut value = line;
                    if pane != 1
                        && let Some((key, rest)) = line.split_once(':')
                        && key.len() < 72
                        && (pane == 2 || key.trim().starts_with('"'))
                    {
                        code(&format!("{key}: ")).color(ink(0x4755a9)).show(ui);
                        value = rest.trim_start();
                    }
                    let color = if r.status == 0 {
                        RED
                    } else if value.starts_with('"') {
                        TEAL
                    } else if value.starts_with(['t', 'f']) {
                        ink(0xac591a)
                    } else {
                        TEXT
                    };
                    code(value).color(color).wrap(true).break_all(true).show(ui);
                });
            }
        });
}

pub fn render(ui: &mut Ui<'_>, ops: &mut std::slice::Iter<Op>, app: &mut App) {
    while let Some(op) = ops.next() {
        let busy = app.state.busy != 0;
        match op {
            Op::Open(style) => {
                let layout = match style.as_str() {
                    "end" => return,
                    "spacer" => {
                        spacer().show(ui);
                        continue;
                    }
                    "shell" => row().width_full().height_full().background(ink(0xf0f4f6)),
                    "sidebar" => column()
                        .width(240.)
                        .shrink(0.)
                        .height_full()
                        .padding([26., 16.])
                        .gap(7.)
                        .background(NAV),
                    "main" => column()
                        .height_full()
                        .flex_width()
                        .min_width(0.)
                        .padding([24., 28.])
                        .gap(16.),
                    "row" => row().width_full().align(Align::Center).gap(10.),
                    "settings" => row().width_full().height(88.).align(Align::Center).gap(10.),
                    "library" => {
                        scroll().width_full().flex_height().show_content(
                            ui,
                            column().width_full().gap(5.),
                            |ui| render(ui, ops, app),
                        );
                        continue;
                    }
                    "output" => {
                        output(ui, app);
                        continue;
                    }
                    "card" | "response" => {
                        let card = column()
                            .width_full()
                            .gap(12.)
                            .background(WHITE)
                            .border(1., LINE)
                            .radius(12.)
                            .padding(16.);
                        if style == "response" {
                            card.flex_height().min_height(0.)
                        } else {
                            card
                        }
                    }
                    _ => unreachable!(),
                };
                layout.show(ui, |ui| render(ui, ops, app));
            }
            Op::Label(value, style) => caption(ui, value, style),
            Op::Control(id, title, style) => {
                if action(ui, *id, title, style, busy) {
                    app.pending = Some(*id);
                }
            }
            Op::Input(id, hint) => {
                let d = &mut app.desktop;
                let v = match id {
                    0 => &mut d.form.url,
                    1 => &mut d.form.headers,
                    2 => &mut d.form.body,
                    _ => &mut d.form.name,
                };
                let field = if matches!(*id, 1 | 2) {
                    text_area(hint.as_str(), v).height(88.).width_full()
                } else {
                    text_input(hint.as_str(), v)
                        .height(42.)
                        .flex_width()
                        .min_width(0.)
                };
                let response = field
                    .key((d.revision, *id))
                    .disabled(busy)
                    .placeholder(hint.as_str())
                    .font_size(14.)
                    .background(WHITE)
                    .color(TEXT)
                    .border(1., LINE)
                    .radius(7.)
                    .show(ui);
                if response.submitted && !busy && (*id == 0 || *id == 3) {
                    app.pending = Some(if *id == 0 { 5 } else { 51 });
                }
            }
        }
    }
}
