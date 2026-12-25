//! How LaunchPilot looks: colours, fonts, spacing and every painted piece.
//! The rest of the app says what to show and never names a colour, a size of a
//! font or a shape, so another design replaces only this file.
//!
//! While a Windows contrast theme is on, `of` builds the palette from the system
//! colours, so each piece here follows it without a special case.

use crate::contrast;
use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, FontFamily, FontId, Id, Rect, Stroke, StrokeKind, TextStyle, Vec2};
use launchpilot_core::logic::status_label;
use launchpilot_core::providers::UpdateStatus;
use std::sync::Arc;

/// (fill, text)
type Pair = (Color32, Color32);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    /// Behind the list.
    pub canvas: Color32,
    pub sidebar: Color32,
    /// A launcher's card, the Overview card.
    pub surface: Color32,
    pub tile: Color32,
    /// Text fields.
    pub field: Color32,
    pub line: Color32,
    pub text: Color32,
    /// Secondary text.
    pub weak: Color32,
    pub strong: Color32,
    pub error: Color32,
    /// The view or filter that is on.
    pub selected: Pair,
    /// Under the pointer.
    pub hover: Color32,
    /// The main button of a window.
    pub primary: Pair,
    /// Update available, updating, up to date, unknown.
    pub status: [Pair; 4],
    /// The same four as a dot or a segment, without words on it.
    pub marks: [Color32; 4],
    /// Border of a status chip and badge; only a contrast theme has one.
    pub chip_line: Color32,
}

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub const DARK: Palette = Palette {
    canvas: rgb(0x1b1b1d),
    sidebar: rgb(0x141416),
    surface: rgb(0x232326),
    tile: rgb(0x2b2b2f),
    field: rgb(0x0e0e10),
    line: rgb(0x3c3c40),
    text: rgb(0xcfcfd3),
    weak: rgb(0xa5a5a9),
    strong: rgb(0xffffff),
    error: rgb(0xff8c82),
    selected: (rgb(0x005c80), rgb(0xe6f6ff)),
    hover: rgb(0x303035),
    primary: (rgb(0x7ccbf2), rgb(0x06202c)),
    status: [
        (rgb(0x6e460a), rgb(0xffe0b4)),
        (rgb(0x193c6e), rgb(0xd2e4ff)),
        (rgb(0x19502d), rgb(0xcdf0d7)),
        (rgb(0x3c3c42), rgb(0xe1e1e6)),
    ],
    marks: [rgb(0xffb84d), rgb(0x6fa8ff), rgb(0x5fcf80), rgb(0x9a9aa2)],
    chip_line: Color32::TRANSPARENT,
};

pub const LIGHT: Palette = Palette {
    canvas: rgb(0xf6f6f8),
    sidebar: rgb(0xebebee),
    surface: rgb(0xfdfdfe),
    tile: rgb(0xf4f4f6),
    field: rgb(0xfefefe),
    line: rgb(0xc9c9ce),
    text: rgb(0x303034),
    weak: rgb(0x555559),
    strong: rgb(0x0a0a0c),
    error: rgb(0xaa1414),
    selected: (rgb(0xbfe3f5), rgb(0x04344a)),
    hover: rgb(0xdedee3),
    primary: (rgb(0x005c80), rgb(0xfbfdfe)),
    status: [
        (rgb(0xffd699), rgb(0x5a3200)),
        (rgb(0xc8deff), rgb(0x0a3278)),
        (rgb(0xcdeed4), rgb(0x0f5023)),
        (rgb(0xe4e4e8), rgb(0x37373c)),
    ],
    marks: [rgb(0xb35c00), rgb(0x1f5fc4), rgb(0x1d8042), rgb(0x6e6e76)],
    chip_line: Color32::TRANSPARENT,
};

impl From<contrast::Palette> for Palette {
    /// Words and lines tell things apart here, not colours.
    fn from(p: contrast::Palette) -> Self {
        let plain = (p.window, p.window_text);
        Palette {
            canvas: p.window,
            sidebar: p.window,
            surface: p.window,
            tile: p.window,
            field: p.window,
            line: p.window_text,
            text: p.window_text,
            weak: p.window_text,
            strong: p.window_text,
            error: p.window_text,
            selected: (p.highlight, p.highlight_text),
            hover: p.window,
            primary: plain,
            status: [plain; 4],
            marks: [p.window_text; 4],
            chip_line: p.window_text,
        }
    }
}

/// Place of a status in `Palette::status` and `Palette::marks`.
fn at(s: UpdateStatus) -> usize {
    match s {
        UpdateStatus::UpdateAvailable => 0,
        UpdateStatus::Updating => 1,
        UpdateStatus::UpToDate => 2,
        UpdateStatus::Unknown => 3,
    }
}

/// The palette in use.
pub fn of(ui: &egui::Ui) -> Palette {
    contrast::of(ui.ctx()).map_or(if ui.visuals().dark_mode { DARK } else { LIGHT }, Palette::from)
}

impl Palette {
    fn of_status(&self, s: UpdateStatus) -> Pair {
        self.status[at(s)]
    }

    fn mark(&self, s: UpdateStatus) -> Color32 {
        self.marks[at(s)]
    }

    /// The same colours for egui's own widgets.
    fn visuals(&self, theme: egui::Theme) -> egui::Visuals {
        let mut v = theme.default_visuals();
        v.weak_text_color = Some(self.weak);
        v.panel_fill = self.canvas;
        v.window_fill = self.canvas;
        v.extreme_bg_color = self.field;
        v.window_stroke.color = self.line;
        v.selection.bg_fill = self.selected.0;
        v.selection.stroke.color = self.selected.1;
        v.widgets.noninteractive.bg_stroke.color = self.line;
        v.widgets.noninteractive.fg_stroke.color = self.text;
        v.widgets.inactive.fg_stroke.color = self.text;
        v.widgets.active.fg_stroke.color = self.strong;
        v
    }
}

// ------------------------------------------------------- fonts and spacing
/// Large title of the Overview.
pub fn headline() -> TextStyle {
    TextStyle::Name("headline".into())
}

const FONT_SIZES: [(TextStyle, f32); 4] = [
    (TextStyle::Heading, 18.0),
    (TextStyle::Body, 13.0),
    (TextStyle::Button, 13.0),
    (TextStyle::Small, 11.0),
];
const HEADLINE_SIZE: f32 = 24.0;

pub const SIDEBAR: f32 = 212.0;
/// The sidebar in a narrow window: icons only.
pub const SIDEBAR_NARROW: f32 = 60.0;
/// Below this window width the sidebar is narrow.
pub const NARROW: f32 = 860.0;
pub const LAUNCHER_ICON: f32 = 20.0;
pub const ROW_ICON: f32 = 18.0;
/// The cover in a tile.
pub const COVER: Vec2 = vec2(64.0, 96.0);
/// Tiles are at least this wide.
pub const TILE_MIN: f32 = 250.0;
pub const GAP: f32 = 8.0;

/// Sets fonts, spacing and the look of egui's own widgets. Called at the start
/// and when a Windows contrast theme goes on or off.
pub fn apply(ctx: &egui::Context, system: Option<contrast::Palette>) {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            for (style, size) in FONT_SIZES {
                s.text_styles.insert(style, FontId::proportional(size));
            }
            s.text_styles.insert(headline(), FontId::proportional(HEADLINE_SIZE));
            s.spacing.scroll = Default::default();
            s.spacing.item_spacing = vec2(GAP, 5.0);
            s.spacing.button_padding = vec2(7.0, 2.0);
            s.spacing.interact_size.y = 22.0;
            if let Some(p) = system {
                s.visuals = p.visuals();
                // The scroll bar must not fade into the background.
                s.spacing.scroll.dormant_handle_opacity = 1.0;
                s.spacing.scroll.active_handle_opacity = 1.0;
                s.spacing.scroll.interact_handle_opacity = 1.0;
            } else {
                let p = if theme == egui::Theme::Dark { DARK } else { LIGHT };
                s.visuals = p.visuals(theme);
            }
        });
    }
}

// ----------------------------------------------------------------- frames
pub fn sidebar(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(of(ui).sidebar).inner_margin(egui::Margin::symmetric(8, 8))
}

/// Title, search and filters above the list; also the line below it.
pub fn bar(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(of(ui).canvas).inner_margin(egui::Margin::symmetric(16, 7))
}

pub fn page(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(of(ui).canvas).inner_margin(egui::Margin::symmetric(16, 4))
}

/// A launcher with its games, and the Overview's numbers.
pub fn card(ui: &egui::Ui) -> egui::Frame {
    let p = of(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 7))
}

pub const TILE_PADDING: f32 = 10.0;

pub fn tile(ui: &egui::Ui, rect: Rect) -> egui::Shape {
    let p = of(ui);
    egui::epaint::RectShape::new(rect, CornerRadius::same(6), p.tile, Stroke::new(1.0, p.line), StrokeKind::Inside).into()
}

/// Between two rows of the list.
pub fn row_line(ui: &egui::Ui, y: f32) {
    ui.painter().hline(
        ui.max_rect().x_range(),
        y,
        Stroke::new(
            1.0,
            of(ui).line.gamma_multiply(if contrast::of(ui.ctx()).is_some() { 1.0 } else { 0.5 }),
        ),
    );
}

// ----------------------------------------------------------- small helpers
/// One line of text, cut with "…" at `width`.
fn text(ui: &egui::Ui, s: &str, style: TextStyle, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), style.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Text on a filled pill whose right edge or left edge is at `at`; returns its rect.
fn pill(ui: &egui::Ui, galley: Arc<egui::Galley>, at: egui::Pos2, align: egui::Align2, (fill, color): Pair) -> Rect {
    let size = galley.size() + vec2(12.0, 2.0);
    let rect = align.anchor_size(at, vec2(size.x.max(size.y), size.y));
    let line = Stroke::new(1.0, of(ui).chip_line);
    ui.painter()
        .rect(rect, CornerRadius::same((size.y / 2.0) as u8), fill, line, StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    rect
}

/// Disclosure triangle.
fn chevron(ui: &egui::Ui, c: egui::Pos2, open: bool, color: Color32) {
    let p = if open {
        [vec2(-4.0, -2.0), vec2(0.0, 2.0), vec2(4.0, -2.0)]
    } else {
        [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)]
    };
    let stroke = Stroke::new(1.5, color);
    ui.painter().line_segment([c + p[0], c + p[1]], stroke);
    ui.painter().line_segment([c + p[1], c + p[2]], stroke);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Overview,
    AllGames,
    Changes,
    Report,
    Settings,
    Comfortable,
    Compact,
    Tiles,
}

/// A line drawing on a 16 by 16 grid.
fn glyph(ui: &egui::Ui, g: Glyph, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let at = |x: f32, y: f32| center + vec2(x - 8.0, y - 8.0);
    let p = ui.painter();
    let path = |points: &[(f32, f32)]| {
        for w in points.windows(2) {
            p.line_segment([at(w[0].0, w[0].1), at(w[1].0, w[1].1)], stroke);
        }
    };
    let square = |x: f32, y: f32, w: f32, h: f32| p.rect_stroke(Rect::from_min_size(at(x, y), vec2(w, h)), 0.0, stroke, StrokeKind::Middle);
    match g {
        Glyph::Overview => {
            path(&[(1.5, 8.0), (8.0, 2.0), (14.5, 8.0)]);
            path(&[(3.5, 7.0), (3.5, 13.5), (12.5, 13.5), (12.5, 7.0)]);
        }
        Glyph::AllGames => [3.5, 8.0, 12.5].iter().for_each(|y| path(&[(2.0, *y), (14.0, *y)])),
        Glyph::Changes => {
            p.circle_stroke(at(8.0, 8.0), 6.0, stroke);
            path(&[(8.0, 4.5), (8.0, 8.0), (10.5, 9.5)]);
        }
        Glyph::Report => {
            square(3.0, 2.5, 10.0, 11.5);
            [6.0, 8.5, 11.0].iter().for_each(|y| path(&[(5.5, *y), (10.5, *y)]));
        }
        Glyph::Settings => {
            path(&[(2.0, 4.5), (8.5, 4.5)]);
            path(&[(12.5, 4.5), (14.0, 4.5)]);
            path(&[(2.0, 11.5), (3.5, 11.5)]);
            path(&[(7.5, 11.5), (14.0, 11.5)]);
            p.circle_stroke(at(10.5, 4.5), 2.0, stroke);
            p.circle_stroke(at(5.5, 11.5), 2.0, stroke);
        }
        Glyph::Comfortable => {
            for (y, x) in [(3.0, 14.0), (6.0, 9.0), (10.0, 14.0), (13.0, 9.0)] {
                path(&[(2.0, y), (x, y)]);
            }
        }
        Glyph::Compact => [3.0, 6.3, 9.6, 13.0].iter().for_each(|y| path(&[(2.0, *y), (14.0, *y)])),
        Glyph::Tiles => {
            for (x, y) in [(2.5, 2.5), (9.5, 2.5), (2.5, 9.5), (9.5, 9.5)] {
                square(x, y, 4.0, 4.0);
            }
        }
    }
}

/// A cover, filling `rect`; what does not fit is cut off evenly.
pub fn cover(ui: &egui::Ui, rect: Rect, texture: &egui::TextureHandle) {
    let size = texture.resolution_vec2();
    let shown = (rect.size() / size).max_elem();
    let part = rect.size() / (size * shown);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}

/// An icon, small in the middle where a cover would be; the first letter of the
/// name until it is there, or if there is none.
pub fn icon(ui: &egui::Ui, rect: Rect, texture: Option<egui::TextureId>, name: &str) {
    let p = of(ui);
    let side = rect.width().min(rect.height());
    let upright = rect.height() > rect.width() + 1.0;
    let square = Rect::from_center_size(rect.center(), Vec2::splat(if upright { side * 0.5 } else { side }));
    if texture.is_none() || upright {
        ui.painter().rect(rect, 4.0, p.hover, Stroke::new(1.0, p.line), StrokeKind::Inside);
    }
    if let Some(t) = texture {
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(t, square, uv, Color32::WHITE);
        return;
    }
    let letter = name.chars().next().map_or(String::new(), |c| c.to_uppercase().collect());
    let font = FontId::new(side * 0.6, FontFamily::Proportional);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, letter, font, p.text);
}

// ---------------------------------------------------------------- widgets
/// The status of a game, in words on its colour.
pub fn chip(ui: &mut egui::Ui, status: UpdateStatus) -> egui::Response {
    let p = of(ui);
    let (fill, color) = p.of_status(status);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, p.chip_line))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            let text = egui::RichText::new(status_label(status)).color(color).small();
            ui.add(egui::Label::new(text).extend())
        })
        .inner
}

/// The button a window is about; an ordinary one in a contrast theme.
pub fn primary(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let (fill, color) = of(ui).primary;
    egui::Button::new(egui::RichText::new(text).color(color)).fill(fill)
}

/// `ui.add_enabled` that shows a disabled button in GrayText in a contrast theme.
pub fn button(ui: &mut egui::Ui, enabled: bool, button: egui::Button<'_>) -> egui::Response {
    let Some(p) = contrast::of(ui.ctx()).filter(|_| !enabled) else {
        return ui.add_enabled(enabled, button);
    };
    let before = ui.visuals().clone();
    p.gray_out(ui.visuals_mut());
    let r = ui.add_enabled(false, button);
    *ui.visuals_mut() = before;
    r
}

/// In a contrast theme the focused control gets a ring of its own: frameless
/// rows and headers would otherwise show no focus at all there.
pub fn focus_ring(ctx: &egui::Context) {
    let Some(p) = contrast::of(ctx) else { return };
    let focused = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id));
    if let Some(r) = focused.filter(|r| r.interact_rect.is_positive()) {
        ctx.layer_painter(r.layer_id).rect_stroke(
            r.interact_rect.expand(2.0),
            0.0,
            Stroke::new(2.0, p.window_text),
            StrokeKind::Outside,
        );
    }
}

/// Outside a contrast theme the painted controls show focus themselves.
fn own_focus(ui: &egui::Ui, r: &egui::Response) {
    if r.has_focus() && contrast::of(ui.ctx()).is_none() {
        ui.painter()
            .rect_stroke(r.rect, 5.0, Stroke::new(2.0, of(ui).strong), StrokeKind::Inside);
    }
}

pub enum NavIcon<'a> {
    Glyph(Glyph),
    /// A launcher: its icon, if read already.
    Launcher(Option<egui::TextureId>, &'a str),
}

/// One entry of the sidebar.
pub struct NavItem<'a> {
    pub icon: NavIcon<'a>,
    pub name: &'a str,
    /// Second line, empty for none.
    pub caption: &'a str,
    pub running: bool,
    /// Waiting updates; 0 for none.
    pub updates: usize,
    /// A plain number at the end, in place of a badge.
    pub count: Option<usize>,
    pub failed: bool,
    pub selected: bool,
}

pub fn nav_item(ui: &mut egui::Ui, id: Id, item: &NavItem) -> egui::Response {
    let p = of(ui);
    let narrow = ui.available_width() < 100.0;
    let height = if item.caption.is_empty() { 32.0 } else { 42.0 };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let r = ui.interact(rect, id, egui::Sense::click());
    let (fill, color, weak) = if item.selected {
        (p.selected.0, p.selected.1, p.selected.1)
    } else {
        (if r.hovered() { p.hover } else { Color32::TRANSPARENT }, p.text, p.weak)
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    let middle = rect.center().y;
    let center = pos2(if narrow { rect.center().x } else { rect.left() + 20.0 }, middle);
    match item.icon {
        NavIcon::Glyph(g) => glyph(ui, g, center, color),
        NavIcon::Launcher(t, name) => icon(ui, Rect::from_center_size(center, Vec2::splat(LAUNCHER_ICON)), t, name),
    }
    if item.running {
        let at = center + Vec2::splat(LAUNCHER_ICON / 2.0);
        let edge = if item.selected { p.selected.0 } else { p.sidebar };
        ui.painter().circle(at, 4.5, p.mark(UpdateStatus::UpToDate), Stroke::new(1.5, edge));
    }
    let edge = if narrow {
        pos2(rect.right() - 1.0, rect.top() + 1.0)
    } else {
        pos2(rect.right() - 8.0, middle)
    };
    let align = if narrow {
        egui::Align2::RIGHT_TOP
    } else {
        egui::Align2::RIGHT_CENTER
    };
    let mut right = rect.right() - 8.0;
    let small = |s: &str, c| text(ui, s, TextStyle::Small, c, f32::INFINITY);
    if item.failed {
        right = pill(ui, small("!", p.canvas), edge, align, (p.error, p.canvas)).left();
    } else if item.updates > 0 {
        let pair = p.of_status(UpdateStatus::UpdateAvailable);
        right = pill(ui, small(&item.updates.to_string(), pair.1), edge, align, pair).left();
    } else if let Some(n) = item.count.filter(|_| !narrow) {
        let g = small(&n.to_string(), weak);
        right -= g.size().x;
        ui.painter().galley(pos2(right, middle - g.size().y / 2.0), g, weak);
    }
    if !narrow {
        let left = rect.left() + 40.0;
        let name = text(ui, item.name, TextStyle::Body, color, right - left - 6.0);
        let caption = text(ui, item.caption, TextStyle::Small, weak, right - left - 6.0);
        let lines = name.size().y + if item.caption.is_empty() { 0.0 } else { caption.size().y };
        let top = middle - lines / 2.0;
        let second = top + name.size().y;
        ui.painter().galley(pos2(left, top), name, color);
        if !item.caption.is_empty() {
            ui.painter().galley(pos2(left, second), caption, weak);
        }
    }
    own_focus(ui, &r);
    r
}

/// The line above a launcher's games.
pub struct LaneHeader<'a> {
    pub icon: Option<egui::TextureId>,
    pub name: &'a str,
    pub running: bool,
    pub badge: &'a str,
    /// The badge says that something is wrong, or that an update waits.
    pub badge_colors: BadgeKind,
    pub meta: &'a str,
    /// None: it does not fold.
    pub open: Option<bool>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum BadgeKind {
    Failed,
    Waiting,
    Quiet,
}

pub fn lane_header(ui: &mut egui::Ui, id: Id, h: &LaneHeader) -> egui::Response {
    let p = of(ui);
    let width = ui.available_width();
    let icon_left = if h.open.is_some() { 20.0 } else { 0.0 };
    let left = icon_left + LAUNCHER_ICON + 8.0;
    let title = if h.running {
        format!("{} · running", h.name)
    } else {
        h.name.to_string()
    };
    let name = text(ui, &title, TextStyle::Button, p.strong, width - left);
    let colors = match h.badge_colors {
        BadgeKind::Failed => (p.canvas, p.error),
        BadgeKind::Waiting => p.of_status(UpdateStatus::UpdateAvailable),
        BadgeKind::Quiet => p.of_status(UpdateStatus::Unknown),
    };
    let badge = text(ui, h.badge, TextStyle::Small, colors.1, width - left);
    let badge_width = if h.badge.is_empty() { 0.0 } else { badge.size().x + 20.0 };
    let meta = text(ui, h.meta, TextStyle::Small, p.weak, width - left);
    // The details go to a second line when they do not fit.
    let one_line = left + name.size().x + badge_width + meta.size().x + 24.0 <= width;
    let height = if one_line { 26.0 } else { 42.0 };
    let (_, rect) = ui.allocate_space(vec2(width, height));
    let sense = if h.open.is_some() {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let r = ui.interact(rect, id, sense);
    if r.hovered() && h.open.is_some() {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    let y = if one_line { rect.center().y } else { rect.top() + 13.0 };
    if let Some(open) = h.open {
        chevron(ui, pos2(rect.left() + 8.0, y), open, p.weak);
    }
    let at = pos2(rect.left() + icon_left + LAUNCHER_ICON / 2.0, y);
    icon(ui, Rect::from_center_size(at, Vec2::splat(LAUNCHER_ICON)), h.icon, h.name);
    let x = rect.left() + left;
    let after = x + name.size().x + 10.0;
    ui.painter().galley(pos2(x, y - name.size().y / 2.0), name, p.strong);
    if !h.badge.is_empty() {
        pill(ui, badge, pos2(after, y), egui::Align2::LEFT_CENTER, colors);
    }
    let at = if one_line {
        pos2(rect.right() - meta.size().x - 6.0, y - meta.size().y / 2.0)
    } else {
        pos2(x, rect.top() + 25.0)
    };
    ui.painter().galley(at, meta, p.weak);
    own_focus(ui, &r);
    r
}

/// A smaller header that shows or hides what is under it.
pub fn fold_header(ui: &mut egui::Ui, id: Id, label: &str, open: bool) -> egui::Response {
    let p = of(ui);
    let g = text(ui, label, TextStyle::Body, p.weak, ui.available_width() - 28.0);
    let (_, rect) = ui.allocate_space(vec2(g.size().x + 28.0, 24.0));
    let r = ui.interact(rect, id, egui::Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    chevron(ui, pos2(rect.left() + 8.0, rect.center().y), open, p.weak);
    ui.painter()
        .galley(pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0), g, p.weak);
    own_focus(ui, &r);
    r
}

/// The four statuses in proportion to their number of games.
pub fn proportions(ui: &mut egui::Ui, counts: [usize; 4]) {
    let p = of(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 8.0));
    let present = counts.iter().filter(|n| **n > 0).count();
    let total: usize = counts.iter().sum();
    if total == 0 {
        return;
    }
    let gap = 3.0;
    let room = (rect.width() - gap * (present as f32 - 1.0)).max(0.0);
    let mut x = rect.left();
    for (n, color) in counts.into_iter().zip(p.marks) {
        if n == 0 {
            continue;
        }
        // A few games among a thousand must still be visible.
        let w = (room * n as f32 / total as f32).max(3.0).min(rect.right() - x);
        let part = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        ui.painter().rect_filled(part, 2.0, color);
        x += w + gap;
    }
}

/// One of the Overview's numbers.
pub fn stat(ui: &mut egui::Ui, id: Id, width: f32, status: UpdateStatus, number: &str, note: &str) -> egui::Response {
    let p = of(ui);
    let (_, rect) = ui.allocate_space(vec2(width, 62.0));
    let r = ui.interact(rect, id, egui::Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 5.0, p.hover);
    }
    let inner = rect.shrink2(vec2(8.0, 5.0));
    let n = text(ui, number, TextStyle::Heading, p.strong, inner.width());
    let mark = pos2(inner.left() + 5.0, inner.top() + 10.0);
    ui.painter().circle_filled(mark, 4.0, p.mark(status));
    let label = text(ui, status_word(status), TextStyle::Body, p.text, inner.width() - n.size().x - 24.0);
    let after = inner.left() + 16.0 + label.size().x + 8.0;
    ui.painter()
        .galley(pos2(inner.left() + 16.0, mark.y - label.size().y / 2.0), label, p.text);
    ui.painter().galley(pos2(after, mark.y - n.size().y / 2.0), n, p.strong);
    let mut job = egui::text::LayoutJob::simple(note.into(), TextStyle::Small.resolve(ui.style()), p.weak, inner.width());
    job.wrap.max_rows = 2;
    let note = ui.painter().layout_job(job);
    ui.painter().galley(pos2(inner.left(), inner.top() + 23.0), note, p.weak);
    own_focus(ui, &r);
    r
}

pub fn status_word(s: UpdateStatus) -> &'static str {
    match s {
        UpdateStatus::UpdateAvailable => "Update available",
        UpdateStatus::Updating => "Updating",
        UpdateStatus::UpToDate => "Up to date",
        UpdateStatus::Unknown => "Unknown",
    }
}

/// One of several choices next to each other, drawn as a picture.
pub fn glyph_button(ui: &mut egui::Ui, g: Glyph, on: bool) -> egui::Response {
    let p = of(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 24.0), egui::Sense::click());
    let (fill, color) = if on {
        p.selected
    } else {
        (if r.hovered() { p.hover } else { Color32::TRANSPARENT }, p.text)
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    glyph(ui, g, rect.center(), color);
    own_focus(ui, &r);
    r
}

/// How much of a download is done, 0 to 1.
pub fn progress(ui: &mut egui::Ui, part: f32) -> egui::Response {
    let p = of(ui);
    let height = ui.text_style_height(&TextStyle::Body);
    let (rect, r) = ui.allocate_exact_size(vec2(80.0, height), egui::Sense::hover());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 7.0));
    let line = Stroke::new(1.0, p.line);
    ui.painter().rect(track, 3.0, p.field, line, StrokeKind::Inside);
    let mut done = track;
    done.set_width(track.width() * part.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, 3.0, p.mark(UpdateStatus::Updating));
    r.widget_info(|| {
        let mut i = egui::WidgetInfo::new(egui::accesskit::Role::ProgressIndicator);
        i.value = Some((f64::from(part) * 100.0).floor());
        i
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2.x contrast ratio of two opaque colours.
    fn ratio(a: Color32, b: Color32) -> f64 {
        let lum = |c: Color32| {
            let f = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Holds for any palette put in place of these two.
    #[test]
    fn text_colours_reach_wcag_aa_on_their_backgrounds() {
        for p in [DARK, LIGHT] {
            for bg in [p.canvas, p.sidebar, p.surface, p.tile, p.field, p.hover] {
                for (name, c) in [("text", p.text), ("weak", p.weak), ("strong", p.strong)] {
                    assert!(ratio(c, bg) >= 4.5, "{name} on {bg:?}: {}", ratio(c, bg));
                }
            }
            for bg in [p.canvas, p.surface, p.tile] {
                assert!(ratio(p.error, bg) >= 4.5, "{bg:?}");
                // Marks and segments that carry a meaning (WCAG 1.4.11).
                p.marks.iter().for_each(|m| assert!(ratio(*m, bg) >= 3.0, "{m:?} on {bg:?}"));
            }
            for (fill, text) in [p.selected, p.primary].into_iter().chain(p.status) {
                assert!(ratio(text, fill) >= 4.5, "{text:?} on {fill:?}");
            }
            assert!(ratio(p.canvas, p.error) >= 4.5, "the failed badge");
        }
    }
}
