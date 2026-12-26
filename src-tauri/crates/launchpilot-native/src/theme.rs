//! How LaunchPilot looks: colours, fonts, sizes and every painted piece.
//! The rest of the app says what to show and never names a colour, a size of a
//! font or a shape, so another design replaces only this file.
//!
//! The accent comes from the picture of the game on the Overview (`set_accent`)
//! and never stands for a status. What lies on that picture is always dark, in
//! the light theme too (`over_art`).
//!
//! While a Windows contrast theme is on, `of` builds the palette from the system
//! colours, and pictures, gradients and the accent are left out.

use crate::contrast;
use eframe::egui::epaint::text::{FallbackRequest, FontInsert, FontProvider, FontTweak, VariationCoords};
use eframe::egui::epaint::{Mesh, RectShape};
use eframe::egui::text::{FontData, FontDefinitions, LayoutJob, TextWrapping};
use eframe::egui::{
    self, emath::easing, pos2, vec2, Color32, CornerRadius, FontFamily, FontId, Id, Rect, Shape, Stroke, StrokeKind, TextStyle, Vec2,
};
use launchpilot_core::logic::status_label;
use launchpilot_core::providers::UpdateStatus;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    /// Behind the games.
    pub canvas: Color32,
    /// Sidebar, status bar, cards, dialogs.
    pub surface: Color32,
    /// On a surface: the current view, quiet buttons.
    pub raised: Color32,
    /// Under the pointer.
    pub hover: Color32,
    /// Text fields.
    pub field: Color32,
    pub line: Color32,
    pub text: Color32,
    /// Secondary text.
    pub weak: Color32,
    pub error: Color32,
    /// The filter that is on: (fill, text).
    pub chosen: (Color32, Color32),
    /// Update available, updating, up to date, unknown: as text, icon or outline.
    pub marks: [Color32; 4],
    /// Behind a chip of the same four, and the text on it.
    pub chips: [(Color32, Color32, Color32); 4],
    /// Text on the accent.
    pub ink: Color32,
}

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

const NONE: Color32 = Color32::TRANSPARENT;
const INK: Color32 = rgb(0x10131a);
const AMBER: Color32 = rgb(0xf5b83d);
const BLUE: Color32 = rgb(0x5cc8f0);

pub const DARK: Palette = Palette {
    canvas: rgb(0x101319),
    surface: rgb(0x181c24),
    raised: rgb(0x222834),
    hover: rgb(0x2b3342),
    field: rgb(0x101319),
    line: rgb(0x2c3340),
    text: rgb(0xeef1f5),
    weak: rgb(0xa3acba),
    error: rgb(0xff7a70),
    chosen: (rgb(0xeef1f5), INK),
    marks: [AMBER, BLUE, rgb(0x6fd08c), rgb(0x9aa3b2)],
    // (fill, text, border)
    chips: [
        (AMBER, INK, NONE),
        (BLUE, INK, NONE),
        (rgb(0x222834), rgb(0x6fd08c), rgb(0x2f5c40)),
        (rgb(0x222834), rgb(0x9aa3b2), rgb(0x596273)),
    ],
    ink: INK,
};

pub const LIGHT: Palette = Palette {
    canvas: rgb(0xf3f4f7),
    surface: rgb(0xffffff),
    raised: rgb(0xe8ebf0),
    hover: rgb(0xdde1e8),
    field: rgb(0xffffff),
    line: rgb(0xcdd3dc),
    text: rgb(0x171b22),
    weak: rgb(0x505967),
    error: rgb(0xb3261e),
    chosen: (rgb(0x222834), rgb(0xffffff)),
    marks: [rgb(0x8a5a00), rgb(0x0a678f), rgb(0x1b7338), rgb(0x5a6473)],
    chips: [
        (AMBER, INK, NONE),
        (BLUE, INK, NONE),
        (rgb(0xe3f3e8), rgb(0x1b6b35), rgb(0xa9d4b7)),
        (rgb(0xe8ebf0), rgb(0x505967), rgb(0x8a94a3)),
    ],
    ink: INK,
};

/// The accent while there is no picture to take one from.
const PLAIN_ACCENT: Color32 = rgb(0x8fa3bf);

impl From<contrast::Palette> for Palette {
    /// Words and lines tell things apart here, not colours.
    fn from(p: contrast::Palette) -> Self {
        let chip = (p.window, p.window_text, p.window_text);
        Palette {
            canvas: p.window,
            surface: p.window,
            raised: p.window,
            hover: p.window,
            field: p.window,
            line: p.window_text,
            text: p.window_text,
            weak: p.window_text,
            error: p.window_text,
            chosen: (p.highlight, p.highlight_text),
            marks: [p.window_text; 4],
            chips: [chip; 4],
            ink: p.window_text,
        }
    }
}

/// Place of a status in `Palette::marks` and `Palette::chips`.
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

pub fn plain(ui: &egui::Ui) -> bool {
    contrast::of(ui.ctx()).is_some()
}

/// Takes the accent from the picture that is shown; None: the plain one.
pub fn set_accent(ctx: &egui::Context, accent: Option<Color32>) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("accent"), accent.unwrap_or(PLAIN_ACCENT)));
}

fn accent(ui: &egui::Ui) -> Color32 {
    let set = ui.data(|d| d.get_temp(Id::unique("accent")));
    contrast::of(ui.ctx()).map_or(set.unwrap_or(PLAIN_ACCENT), |p| p.highlight)
}

#[cfg(test)]
pub fn accent_for_tests(ctx: &egui::Context) -> Color32 {
    ctx.data(|d| d.get_temp(Id::unique("accent"))).unwrap_or(PLAIN_ACCENT)
}

impl Palette {
    fn boxes(&self) -> Color32 {
        mix(self.surface, self.weak, 0.67)
    }

    pub fn mark(&self, s: UpdateStatus) -> Color32 {
        self.marks[at(s)]
    }

    /// The same colours for egui's own widgets.
    fn visuals(&self, theme: egui::Theme) -> egui::Visuals {
        let mut v = theme.default_visuals();
        v.weak_text_color = Some(self.weak);
        v.panel_fill = self.canvas;
        v.window_fill = self.surface;
        v.window_stroke = Stroke::new(1.0, self.line);
        v.window_corner_radius = CornerRadius::same(10);
        v.extreme_bg_color = self.field;
        v.error_fg_color = self.error;
        v.hyperlink_color = self.marks[1];
        v.selection.bg_fill = self.line;
        v.selection.stroke = Stroke::new(1.0, self.text);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
        v.widgets.noninteractive.fg_stroke.color = self.text;
        for (w, fill, line) in [
            (&mut v.widgets.inactive, self.raised, self.line),
            (&mut v.widgets.hovered, self.hover, self.weak),
            (&mut v.widgets.active, self.hover, self.text),
            (&mut v.widgets.open, self.hover, self.line),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke.color = self.text;
            w.corner_radius = CornerRadius::same(6);
            w.expansion = 0.0;
        }
        // Check boxes and radio buttons: a box as dark as the page would not be seen.
        v.widgets.inactive.bg_fill = self.boxes();
        v.widgets.hovered.bg_fill = self.boxes();
        v
    }
}

// ------------------------------------------------------- fonts and spacing
const PLEX: &[u8] = include_bytes!("../fonts/ibm-plex-sans-latin-var.ttf");
const PLEX_EXT: &[u8] = include_bytes!("../fonts/ibm-plex-sans-latin-ext-var.ttf");
/// Shown in Settings: the licence has to come with the fonts.
pub const FONT_LICENCE: &str = include_str!("../fonts/OFL.txt");

fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, semibold())
}

/// IBM Plex Sans in two weights of the same variable font; egui's own fonts
/// stand behind it for other scripts and signs.
fn fonts() -> FontDefinitions {
    let mut all = FontDefinitions::default();
    let others = all.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, weight) in [(FontFamily::Proportional, 400.0), (semibold(), 600.0)] {
        let mut names = Vec::new();
        for (part, bytes) in [("latin", PLEX), ("latin-ext", PLEX_EXT)] {
            let name = format!("plex-{part}-{weight}");
            let tweak = FontTweak {
                coords: VariationCoords::new([(b"wght", weight)]),
                ..Default::default()
            };
            all.font_data
                .insert(name.clone(), Arc::new(FontData::from_static(bytes).tweak(tweak)));
            names.push(name);
        }
        names.extend(others.iter().cloned());
        all.families.insert(family, names);
    }
    all
}

/// A file, and the characters it is asked for.
type WindowsFont = (&'static str, fn(char) -> bool);

/// Chinese, Japanese and Korean fonts are too large to bundle: Windows' own are
/// read, each when the first character it is for is shown (4 to 20 MB, kept in
/// memory from then on). The first in the list that has the character is used.
const WINDOWS_FONTS: [WindowsFont; 5] = [
    ("malgun.ttf", hangul),
    ("YuGothM.ttc", kana),
    ("msyh.ttc", east_asian),
    ("msjh.ttc", east_asian),
    ("msgothic.ttc", east_asian),
];

fn hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}')
}

fn kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff61}'..='\u{ff9f}')
}

// shortcut: a Chinese character looks as in the font read first, whatever its
// language; choose by the whole name if someone minds.
fn east_asian(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}')
}

/// egui asks these in order for a character no font has yet, once for each weight.
fn windows_fonts() -> Vec<Arc<dyn FontProvider>> {
    let folder = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("Fonts");
    let provider = |(file, meant_for): WindowsFont| -> Arc<dyn FontProvider> {
        let path = folder.join(file);
        let read: OnceLock<Option<FontData>> = OnceLock::new();
        Arc::new(move |r: &FallbackRequest| {
            r.cluster.chars().next().filter(|c| meant_for(*c))?;
            // Hinted, the strokes of neighbours touch at the sizes used here.
            let look = FontTweak {
                hinting: Some(false),
                ..Default::default()
            };
            let data = read.get_or_init(|| Some(FontData::from_owned(std::fs::read(&path).ok()?).tweak(look)));
            Some(FontInsert::new(file, data.clone()?, Vec::new()))
        })
    };
    WINDOWS_FONTS.map(provider).into()
}

pub const SIDEBAR: f32 = 188.0;
/// The sidebar in a narrow window: icons only.
pub const SIDEBAR_NARROW: f32 = 52.0;
/// Below this window width the sidebar is narrow.
pub const NARROW: f32 = 900.0;
pub const GAP: f32 = 8.0;
/// Title, search and the main buttons; on the Overview it lies on the picture.
pub const TOP_BAR: f32 = 52.0;
/// The Overview's picture, or more where its text needs it.
pub const HERO: f32 = 268.0;
/// The text on the picture is this wide at most.
pub const HERO_TEXT: f32 = 480.0;
pub const HERO_LEFT: f32 = 28.0;
pub const HERO_BOTTOM: f32 = 30.0;
pub const LOGO: Vec2 = vec2(270.0, 96.0);
/// Covers next to each other are at least this wide.
pub const TILE_MIN: f32 = 100.0;
pub const TILE_GAP: Vec2 = vec2(10.0, 12.0);
const STRIP: f32 = 25.0;
/// Wide cards of the Overview.
pub const CARD_MIN: f32 = 170.0;
pub const CARD_GAP: f32 = 12.0;
pub const CARDS: usize = 4;
/// Under the picture of a card.
const CARD_TEXT: f32 = 68.0;
pub const ROW: f32 = 28.0;
pub const LAUNCHER_ICON: f32 = 20.0;
const RADIUS: u8 = 7;
/// Over a button that is held down.
const PRESSED: Color32 = Color32::from_black_alpha(31);
/// The height of a wide picture that stays when it is cut off.
const BANNER_FOCUS: f32 = 0.22;

/// Left and right of the content.
pub fn margin(ui: &egui::Ui) -> i8 {
    if ui.ctx().content_rect().width() < NARROW {
        14
    } else {
        20
    }
}

/// Sets fonts, spacing and the look of egui's own widgets. Called at the start
/// and when a Windows contrast theme or the animations setting changes.
pub fn apply(ctx: &egui::Context, system: Option<contrast::Palette>, animations: bool) {
    ctx.set_fonts(fonts());
    ctx.set_font_providers(windows_fonts());
    // As egui had it before it was first turned off.
    let now = ctx.global_style();
    let now = (now.animation_time, now.scroll_animation);
    let moving = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(Id::unique("moving"), || now));
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            for (style, f) in [
                (TextStyle::Heading, bold(18.0)),
                (TextStyle::Body, font(13.0)),
                (TextStyle::Button, bold(13.0)),
                (TextStyle::Small, font(12.0)),
            ] {
                s.text_styles.insert(style, f);
            }
            s.spacing.scroll = Default::default();
            s.spacing.item_spacing = vec2(GAP, 5.0);
            s.spacing.button_padding = vec2(12.0, 5.0);
            s.spacing.interact_size.y = 24.0;
            (s.animation_time, s.scroll_animation) = if animations {
                moving
            } else {
                (0.0, egui::style::ScrollAnimation::none())
            };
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

/// What lies on a picture is dark in both themes.
pub fn over_art(ui: &mut egui::Ui) {
    if !plain(ui) {
        ui.style_mut().visuals = DARK.visuals(egui::Theme::Dark);
        // The picture shows through a little.
        ui.visuals_mut().extreme_bg_color = DARK.field.gamma_multiply(0.82);
        ui.visuals_mut().widgets.inactive.weak_bg_fill = DARK.raised.gamma_multiply(0.92);
    }
}

// ----------------------------------------------------------------- frames
pub fn sidebar(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(of(ui).surface).inner_margin(egui::Margin::symmetric(8, 12))
}

/// The line between the sidebar or the status bar and the rest.
pub fn edge(ui: &egui::Ui, from: egui::Pos2, to: egui::Pos2) {
    ui.painter().line_segment([from, to], Stroke::new(1.0, of(ui).line));
}

pub fn status_bar(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(of(ui).surface).inner_margin(egui::Margin::symmetric(12, 1))
}

/// A quiet box around something the user should read.
pub fn note(ui: &egui::Ui) -> egui::Frame {
    let p = of(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 6))
}

// ----------------------------------------------------------------- motion
/// False with the animations of Windows off and in a contrast theme.
pub fn moving(ctx: &egui::Context) -> bool {
    contrast::of(ctx).is_none() && ctx.global_style().animation_time > 0.0
}

/// A value on its way to `to`. It starts from where it is, also when it turns
/// round half way; egui's own `animate_bool` jumps there with an easing. The first
/// time it is asked for it is there already. Asks for frames only on the way.
fn glide(ctx: &egui::Context, id: Id, to: f32, seconds: f32, ease: fn(f32) -> f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let known: Option<(f32, f32, f64, f32)> = ctx.data(|d| d.get_temp(id));
    let (from, goal, start, length) = known.unwrap_or((to, to, now, 0.0));
    let part = if length > 0.0 { (now - start) as f32 / length } else { 1.0 };
    let mut value = if part < 1.0 { from + (goal - from) * ease(part) } else { goal };
    let mut on_the_way = part < 1.0;
    if known.is_none() || goal != to {
        on_the_way = known.is_some() && seconds > 0.0 && moving(ctx);
        if !on_the_way {
            value = to;
        }
        ctx.data_mut(|d| d.insert_temp(id, (value, to, now, if on_the_way { seconds } else { 0.0 })));
    }
    if on_the_way {
        ctx.request_repaint();
    }
    value
}

fn on(yes: bool) -> f32 {
    f32::from(u8::from(yes))
}

/// What is known about a request to update a game; nothing about its download.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Idle,
    /// On its way; the dot that is lit.
    Asking(usize),
    Asked,
    Failed,
}

/// How long a new phase takes to settle; every part of it is a part of this.
const SETTLE: f32 = 0.2;

/// 0 to 1 after a request went into this phase.
pub fn settled(ctx: &egui::Context, id: Id, phase: Phase) -> f32 {
    let all = [matches!(phase, Phase::Asking(_)), phase == Phase::Asked, phase == Phase::Failed];
    let ages = all.map(|now| (now, on(now) * SETTLE));
    let mut age = 1.0;
    for (i, (now, seconds)) in ages.into_iter().enumerate() {
        let t = glide(ctx, id.with(i), on(now), seconds, easing::linear);
        if now {
            age = t;
        }
    }
    age
}

/// How much of new words is there: all of them after 140 ms.
fn fresh(age: f32) -> f32 {
    (age * SETTLE / 0.14).min(1.0)
}

/// The answer to a request comes in from 3 points below its place.
pub fn arriving(ui: &mut egui::Ui, age: f32, add: impl FnOnce(&mut egui::Ui)) {
    let below = egui::emath::TSTransform::from_translation(vec2(0.0, 3.0 * (1.0 - fresh(age))));
    ui.with_visual_transform(below, |ui| {
        ui.multiply_opacity(fresh(age));
        add(ui);
    });
}

/// The window of a game: how far it is on its way from the cover (0) to its place
/// (1), and how much of its content is there. `to` is where it should be.
pub fn opening(ctx: &egui::Context, id: Id, to: f32) -> (f32, f32) {
    let open = to > 0.0;
    let place = if open {
        glide(ctx, id.with("place"), to, 0.2, easing::cubic_out)
    } else {
        glide(ctx, id.with("place"), to, 0.17, easing::cubic_in_out)
    };
    // From 115 to 260 ms; it goes at once.
    let late = |t: f32| ((t - 0.44) / 0.56).max(0.0);
    (place, glide(ctx, id.with("shown"), to, 0.26 * on(open), late))
}

/// The page behind that window.
pub fn backdrop(place: f32) -> Color32 {
    Color32::from_black_alpha((100.0 * place).round() as u8)
}

/// The empty window with its picture, between a cover and the open window.
pub struct Flight {
    pub frame: egui::Frame,
    /// The whole tile; None: it is not to be seen, so the window only fades.
    pub cover: Option<Rect>,
    pub window: Rect,
    pub banner: Rect,
    pub picture: Option<egui::TextureHandle>,
    pub name: String,
}

impl Flight {
    pub fn paint(&self, painter: &egui::Painter, at: egui::layers::ShapeIdx, place: f32) {
        // Near the cover it fades: that one lies under it.
        let mut painter = painter.clone();
        painter.set_opacity(if self.cover.is_some() { place / 0.25 } else { place });
        let rect = self.cover.map_or(self.window, |c| c.lerp_towards(&self.window, place));
        let mut out = vec![self.frame.paint(rect - self.frame.total_margin())];
        let from = self.cover.map_or(self.banner, above_strip);
        let rect = from.lerp_towards(&self.banner, place);
        let radius = CornerRadius::same(RADIUS);
        match &self.picture {
            Some(t) => out.push(picture(rect, radius, t, vec2(0.5, 0.5 + (BANNER_FOCUS - 0.5) * place), 1.0)),
            None if self.cover.is_some() => out.push(name_slope(rect, radius, &self.name)),
            None => {}
        }
        painter.set(at, Shape::Vec(out));
    }
}

// ----------------------------------------------------------- small helpers
/// One line of text, cut with "…" at `width`.
fn text(ui: &egui::Ui, s: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(s.into(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// The first of `words` that fits on one line, else the last one, cut.
fn first_that_fits(ui: &egui::Ui, words: &[String], font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut all = words.iter().map(|w| text(ui, w, font.clone(), color, width));
    let fits = all.clone().find(|g| !g.elided);
    fits.or_else(|| all.next_back()).unwrap_or_else(|| text(ui, "", font, color, width))
}

/// Paints it with its left edge at x, centred on y; returns its right edge.
fn put(ui: &egui::Ui, g: Arc<egui::Galley>, x: f32, y: f32) -> f32 {
    let (right, top) = (x + g.size().x, y - g.size().y / 2.0);
    ui.painter().galley(pos2(x, top), g, Color32::PLACEHOLDER);
    right
}

/// CSS `hsl()`: hue in degrees, the others 0 to 1.
fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let byte = |v: f32| ((v + m) * 255.0).round() as u8;
    Color32::from_rgb(byte(r), byte(g), byte(b))
}

/// The accent a picture gives: its strongest saturated hue at one fixed
/// lightness, so dark text always fits on it. None for a grey picture.
pub fn accent_of(pixels: impl Iterator<Item = [u8; 3]>) -> Option<Color32> {
    /// Weight, and hue and saturation times weight, per 20 degrees of hue.
    type Bin = [f32; 3];
    let mut bins: [Bin; 18] = Default::default();
    for c in pixels {
        let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let (d, s) = (max - min, if max > 0.0 { (max - min) / max } else { 0.0 });
        if s < 0.25 || max < 0.25 {
            continue;
        }
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        } / 6.0;
        let w = s.powf(1.5) * max;
        let bin = &mut bins[((h * 18.0) as usize).min(17)];
        *bin = [bin[0] + w, bin[1] + h * w, bin[2] + s * w];
    }
    let [w, h, s] = bins.into_iter().max_by(|a, b| a[0].total_cmp(&b[0]))?;
    (w > 0.0).then(|| carrying_ink(h / w * 360.0, (s / w).clamp(0.55, 0.85)))
}

/// The colour of a game without a picture comes from its name.
fn hue(name: &str) -> f32 {
    name.chars().fold(7u32, |a, c| (a * 31 + c as u32) % 360) as f32
}

/// WCAG 2.x contrast ratio of two opaque colours.
fn contrast_ratio(a: Color32, b: Color32) -> f64 {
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

/// A colour of one lightness for every hue, except that blue and violet get as much
/// more as the dark text on them needs.
fn carrying_ink(hue: f32, saturation: f32) -> Color32 {
    let mut lightness = 0.64;
    loop {
        let c = hsl(hue, saturation, lightness);
        if contrast_ratio(INK, c) >= 4.5 || lightness > 0.9 {
            return c;
        }
        lightness += 0.01;
    }
}

/// The accent of a game without a picture.
pub fn accent_of_name(name: &str) -> Color32 {
    carrying_ink(hue(name), 0.45)
}

fn mix(a: Color32, b: Color32, part_of_b: f32) -> Color32 {
    a.lerp_to_gamma(b, part_of_b)
}

/// `rect` filled with a straight gradient from its left top (`a`) to its right
/// bottom, 155 degrees as in CSS.
fn slope(rect: Rect, radius: CornerRadius, a: Color32, b: Color32) -> Shape {
    let angle = 155f32.to_radians();
    let dir = vec2(angle.sin(), -angle.cos());
    let length = rect.width() * dir.x.abs() + rect.height() * dir.y.abs();
    let mut mesh = Mesh::default();
    let mut add = |p: egui::Pos2| {
        let t = (p - rect.center()).dot(dir) / length + 0.5;
        mesh.colored_vertex(p, mix(a, b, t.clamp(0.0, 1.0)));
    };
    add(rect.center());
    let corners = [
        (rect.left_top(), radius.nw, vec2(1.0, 1.0)),
        (rect.right_top(), radius.ne, vec2(-1.0, 1.0)),
        (rect.right_bottom(), radius.se, vec2(-1.0, -1.0)),
        (rect.left_bottom(), radius.sw, vec2(1.0, -1.0)),
    ];
    const STEPS: u32 = 6;
    for (i, (corner, r, inward)) in corners.into_iter().enumerate() {
        let r = f32::from(r);
        let middle = corner + inward * r;
        for step in 0..=STEPS {
            let turn = (180.0 + 90.0 * (i as f32 + step as f32 / STEPS as f32)).to_radians();
            add(middle + r * vec2(turn.cos(), turn.sin()));
        }
    }
    let edge = 4 * (STEPS + 1);
    for i in 0..edge {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % edge);
    }
    Shape::mesh(mesh)
}

/// A box whose four corners have colours of their own.
fn fade(rect: Rect, [left_top, right_top, left_bottom, right_bottom]: [Color32; 4]) -> Shape {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), left_top);
    mesh.colored_vertex(rect.right_top(), right_top);
    mesh.colored_vertex(rect.left_bottom(), left_bottom);
    mesh.colored_vertex(rect.right_bottom(), right_bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    Shape::mesh(mesh)
}

/// The colours of a game without a picture.
fn name_slope(rect: Rect, radius: CornerRadius, name: &str) -> Shape {
    let h = hue(name);
    slope(rect, radius, hsl(h, 0.34, 0.25), hsl(h + 28.0, 0.30, 0.11))
}

/// A picture filling `rect`, or `zoom` times larger and cut off there; `focus`
/// says which part stays when some is cut off.
fn picture(rect: Rect, radius: CornerRadius, texture: &egui::TextureHandle, focus: Vec2, zoom: f32) -> Shape {
    let size = texture.resolution_vec2();
    let shown = (rect.size() / size).max_elem();
    let part = rect.size() / (size * shown * zoom);
    let uv = Rect::from_min_size(((Vec2::splat(1.0) - part) * focus).to_pos2(), part);
    RectShape::filled(rect, radius, Color32::WHITE)
        .with_texture(texture.id(), uv)
        .into()
}

fn whole() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Overview,
    AllGames,
    Settings,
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
    match g {
        Glyph::Overview => {
            path(&[(1.5, 8.0), (8.0, 2.0), (14.5, 8.0)]);
            path(&[(3.5, 7.0), (3.5, 13.5), (12.5, 13.5), (12.5, 7.0)]);
        }
        Glyph::AllGames => {
            for (x, y) in [(2.5, 2.0), (9.0, 2.0), (2.5, 9.0), (9.0, 9.0)] {
                p.rect_filled(Rect::from_min_size(at(x, y), vec2(4.5, 5.5)), 1.0, color);
            }
        }
        Glyph::Settings => {
            path(&[(2.0, 4.5), (8.5, 4.5)]);
            path(&[(12.5, 4.5), (14.0, 4.5)]);
            path(&[(2.0, 11.5), (3.5, 11.5)]);
            path(&[(7.5, 11.5), (14.0, 11.5)]);
            p.circle_stroke(at(10.5, 4.5), 2.0, stroke);
            p.circle_stroke(at(5.5, 11.5), 2.0, stroke);
        }
    }
}

fn sign_line(ui: &egui::Ui, left: f32, y: f32, color: Color32, points: Vec<(f32, f32)>) {
    let points = points.into_iter().map(|(x, dy)| pos2(left + x, y - 5.5 + dy)).collect();
    ui.painter().add(Shape::line(points, Stroke::new(1.6, color)));
}

/// The sign of a request, in the place of the sign of a status.
fn phase_sign(ui: &egui::Ui, phase: Phase, age: f32, left: f32, y: f32, color: Color32) {
    let line = |points| sign_line(ui, left, y, color, points);
    match phase {
        Phase::Idle => {}
        Phase::Asking(lit) => {
            for i in 0..3 {
                let color = if i == lit { color } else { color.gamma_multiply(0.35) };
                ui.painter().circle_filled(pos2(left + 1.0 + 4.5 * i as f32, y), 1.5, color);
            }
        }
        Phase::Asked => {
            // The tick of `UpToDate`, drawn in 160 ms: its short part, then the long one.
            let part = (age * SETTLE / 0.16).min(1.0) * 3.0;
            let (a, b, c) = (pos2(1.5, 6.0), pos2(4.3, 8.8), pos2(9.5, 2.8));
            let mut points = vec![a, a.lerp(b, part.min(1.0))];
            if part > 1.0 {
                points.push(b.lerp(c, (part - 1.0) / 2.0));
            }
            line(points.into_iter().map(|p| (p.x, p.y)).collect());
        }
        Phase::Failed => {
            line(vec![(5.5, 1.0), (5.5, 6.8)]);
            line(vec![(5.5, 9.0), (5.5, 10.3)]);
        }
    }
}

/// The sign of a status, 11 by 11, so that it does not depend on colour alone.
fn sign(ui: &egui::Ui, s: UpdateStatus, left: f32, y: f32, color: Color32) {
    let line = |points| sign_line(ui, left, y, color, points);
    let arc = |x: f32, y: f32, r: f32, from: f32, to: f32| {
        let turn = |i: usize| (from + (to - from) * i as f32 / 12.0).to_radians();
        (0..=12).map(|i| (x + r * turn(i).cos(), y + r * turn(i).sin())).collect()
    };
    match s {
        UpdateStatus::UpdateAvailable => {
            line(vec![(5.5, 1.0), (5.5, 7.0)]);
            line(vec![(2.5, 4.5), (5.5, 7.5), (8.5, 4.5)]);
            line(vec![(1.5, 10.0), (9.5, 10.0)]);
        }
        UpdateStatus::Updating => line(arc(5.5, 5.5, 4.0, 0.0, 307.0)),
        UpdateStatus::UpToDate => line(vec![(1.5, 6.0), (4.3, 8.8), (9.5, 2.8)]),
        UpdateStatus::Unknown => {
            let mut hook: Vec<_> = arc(5.4, 3.5, 2.2, 180.0, 400.0);
            hook.push((5.5, 7.2));
            line(hook);
            line(vec![(5.5, 9.0), (5.5, 10.3)]);
        }
    }
}

/// An icon, or the first letter of the name until it is there or if there is none.
fn icon(ui: &egui::Ui, rect: Rect, texture: Option<egui::TextureId>, name: &str) {
    let p = of(ui);
    if let Some(t) = texture {
        ui.painter().image(t, rect, whole(), Color32::WHITE);
        return;
    }
    ui.painter().rect(rect, 5.0, p.raised, Stroke::new(1.0, p.line), StrokeKind::Inside);
    letter(ui, rect.center(), name, bold(rect.height() * 0.55), p.text);
}

fn letter(ui: &egui::Ui, center: egui::Pos2, name: &str, font: FontId, color: Color32) {
    let letter = name.chars().next().map_or(String::new(), |c| c.to_uppercase().collect());
    ui.painter().text(center, egui::Align2::CENTER_CENTER, letter, font, color);
}

// ------------------------------------------------------- pictures of games
/// What stands for a game.
#[derive(Clone, Copy)]
pub struct Art<'a> {
    pub texture: Option<&'a egui::TextureHandle>,
    pub icon: Option<egui::TextureId>,
    pub name: &'a str,
    pub launcher: &'a str,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Upright,
    Wide,
    Thumb,
}

/// The picture; without one, the name on colours made from it.
fn art(ui: &egui::Ui, rect: Rect, radius: CornerRadius, a: &Art, format: Format, zoom: f32) {
    let clip = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if let Some(t) = a.texture {
        clip.add(picture(rect, radius, t, vec2(0.5, 0.5), zoom));
        return;
    }
    let p = of(ui);
    let h = hue(a.name);
    let plain = plain(ui);
    if !plain {
        clip.add(name_slope(rect, radius, a.name));
    }
    let faint = hsl(h, 0.40, 0.70);
    let first = |size: f32, x: f32, y: f32, part: f32| {
        let s: String = a.name.chars().next().map_or(String::new(), |c| c.to_uppercase().collect());
        clip.text(pos2(x, y), egui::Align2::RIGHT_CENTER, s, bold(size), faint.gamma_multiply(part));
    };
    if format == Format::Thumb {
        if !plain {
            first(26.0, rect.right() - 2.0, rect.center().y - 2.0, 0.5);
        }
        return;
    }
    if !plain {
        first(128.0, rect.right() + 6.0, rect.top() + 44.0, 0.13);
    }
    let (title, small) = if plain { (p.text, p.weak) } else { (DARK.text, hsl(h, 0.30, 0.78)) };
    let square = |at: egui::Pos2| {
        let r = Rect::from_min_size(at, Vec2::splat(26.0));
        if let Some(t) = a.icon {
            clip.image(t, r, whole(), Color32::WHITE);
        } else if !plain {
            clip.rect_filled(r, 6.0, hsl(h, 0.45, 0.62));
            clip.rect_filled(r.shrink(7.0), 2.0, hsl(h, 0.34, 0.20));
        }
    };
    let bottom = rect.bottom() - 9.0;
    if format == Format::Wide {
        if plain {
            return;
        }
        square(pos2(rect.left() + 8.0, bottom - 26.0));
        // The name of the game stands under a card and above a window's picture.
        let launcher = text(ui, a.launcher, font(12.0), small, rect.width() - 51.0);
        let y = bottom - 13.0 - launcher.size().y / 2.0;
        clip.galley(pos2(rect.left() + 43.0, y), launcher, small);
        return;
    }
    let width = rect.width() - 16.0;
    let mut job = LayoutJob::simple(a.name.into(), bold(13.5), title, width);
    job.wrap.max_rows = 3;
    let name = ui.painter().layout_job(job);
    let launcher = text(ui, a.launcher, font(10.5), small, width);
    let x = rect.left() + 8.0;
    let y = bottom - launcher.size().y;
    let top = y - name.size().y;
    clip.galley(pos2(x, y), launcher, small);
    clip.galley(pos2(x, top), name, title);
    square(pos2(x, top - 6.0 - 26.0));
}

/// Which launcher a game belongs to, on a corner of its picture.
fn badge(ui: &egui::Ui, at: egui::Pos2, texture: Option<egui::TextureId>, launcher: &str) {
    let rect = Rect::from_min_size(at, Vec2::splat(19.0));
    let p = if plain(ui) { of(ui) } else { DARK };
    let line = Stroke::new(1.0, if plain(ui) { p.line } else { NONE });
    let fill = if plain(ui) { p.canvas } else { p.canvas.gamma_multiply(0.92) };
    ui.painter().rect(rect, 4.0, fill, line, StrokeKind::Inside);
    match texture {
        Some(t) => drop(ui.painter().image(t, rect.shrink(3.0), whole(), Color32::WHITE)),
        None => letter(ui, rect.center(), launcher, bold(10.0), p.text),
    }
}

/// How a game is marked.
#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    Status(UpdateStatus),
    /// Ignored, or from an older check: not coloured.
    Quiet(UpdateStatus),
}

impl Mark {
    fn status(self) -> UpdateStatus {
        let (Mark::Status(s) | Mark::Quiet(s)) = self;
        s
    }
    fn pending(self) -> bool {
        matches!(self, Mark::Status(UpdateStatus::UpdateAvailable | UpdateStatus::Updating))
    }
}

pub struct Tile<'a> {
    pub art: Art<'a>,
    /// Whose game it is, where the view mixes launchers: its icon, if read already.
    pub launcher: Option<Option<egui::TextureId>>,
    pub mark: Mark,
    /// In the strip under the cover, and at its right end.
    pub text: &'a str,
    pub end: &'a str,
    /// Part of the download that is done.
    pub progress: Option<f32>,
    /// The strip is the Update button.
    pub button: Option<&'a egui::Response>,
    /// What became of its last request, and `settled` of that.
    pub request: (Phase, f32),
    /// The light a raised cover throws below it.
    pub glow: Color32,
}

/// The strip under a cover.
pub fn tile_strip(rect: Rect) -> Rect {
    Rect::from_min_max(pos2(rect.left(), rect.bottom() - STRIP), rect.max)
}

fn above_strip(tile: Rect) -> Rect {
    Rect::from_min_max(tile.min, pos2(tile.right(), tile_strip(tile).top()))
}

pub fn tile_height(ui: &egui::Ui, width: f32) -> f32 {
    // Without a picture only the name needs room.
    (width * if plain(ui) { 0.8 } else { 1.5 }).round() + STRIP
}

/// A cover with its status under it.
pub fn tile(ui: &egui::Ui, r: &egui::Response, t: &Tile) {
    let p = of(ui);
    // Only what is painted moves: the place that feels the pointer stays.
    let (ctx, moves) = (ui.ctx(), moving(ui.ctx()));
    let held = moves && r.is_pointer_button_down_on();
    let raised = moves && r.hovered() && !held;
    let seconds = match (raised, held) {
        (true, _) => 0.12,
        (_, true) => 0.06,
        _ => 0.2,
    };
    let lift = glide(ctx, r.id.with("lift"), on(raised), seconds, easing::cubic_out);
    let dark = glide(ctx, r.id.with("held"), on(held), 0.06, easing::linear);
    let scale = ctx.pixels_per_point();
    // Whole pixels, or the text would shimmer.
    let up = (2.0 * lift * scale).round() / scale;
    let moved = |r: &egui::Response| {
        let mut r = r.clone();
        r.rect = r.rect.translate(vec2(0.0, -up));
        r
    };
    let r = &moved(r);
    let rect = r.rect;
    if lift > 0.0 {
        let shadow = egui::Shadow {
            offset: [0, 14],
            blur: 20,
            spread: 0,
            color: t.glow.gamma_multiply(lift),
        };
        ui.painter().add(shadow.as_shape(rect.shrink(12.0), RADIUS));
    }
    let strip = tile_strip(rect);
    let cover = above_strip(rect);
    let status = t.mark.status();
    let (phase, age) = t.request;
    let full = t.mark == Mark::Status(UpdateStatus::UpdateAvailable) && !plain(ui);
    let idle = phase == Phase::Idle;
    let pressed = t.button.filter(|b| idle && b.enabled() && (b.hovered() || b.has_focus()));
    let (fill, color) = if phase == Phase::Asked {
        (p.raised, p.text)
    } else if phase == Phase::Failed {
        (p.surface, p.error)
    } else if pressed.is_some() && !plain(ui) {
        (accent(ui), p.ink)
    } else if full {
        (p.chips[0].0, p.chips[0].1)
    } else if t.mark.pending() {
        (p.surface, p.text)
    } else {
        (p.surface, p.weak)
    };
    let (top, bottom) = (
        CornerRadius {
            nw: RADIUS,
            ne: RADIUS,
            sw: 0,
            se: 0,
        },
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: RADIUS,
            se: RADIUS,
        },
    );
    ui.painter().rect_filled(strip, bottom, fill);
    art(ui, cover, top, &t.art, Format::Upright, 1.0 + 0.04 * lift);
    if t.art.texture.is_none() && plain(ui) {
        ui.painter().hline(rect.x_range(), strip.top(), Stroke::new(1.0, p.line));
    }
    if let Some(done) = t.progress {
        let bar = Rect::from_min_size(strip.min, vec2(strip.width() * done.clamp(0.0, 1.0), 3.0));
        ui.painter().rect_filled(bar, 0.0, p.mark(UpdateStatus::Updating));
    }
    let sign_color = match t.mark {
        _ if full => color,
        Mark::Status(s) => p.mark(s),
        Mark::Quiet(_) => p.weak,
    };
    let y = strip.center().y;
    let down = !plain(ui) && t.button.is_some_and(|b| b.is_pointer_button_down_on());
    // The words of the button: a point lower while it is pressed, one shake when it failed.
    let words_y = y + on(down);
    let aside = if phase == Phase::Failed {
        -3.0 * (age * std::f32::consts::TAU).sin()
    } else {
        0.0
    };
    if idle {
        sign(ui, status, strip.left() + 7.0, words_y, sign_color);
    } else {
        phase_sign(ui, phase, age, strip.left() + 7.0 + aside, words_y, color);
    }
    let f = if t.mark.pending() { bold(11.5) } else { font(11.5) };
    let end = text(ui, t.end, f.clone(), color, strip.width());
    let left = strip.left() + 23.0;
    let mut right = strip.right() - 7.0 - end.size().x;
    // Not on the cover: the name of the game often stands in its corner.
    if let Some(texture) = t.launcher.filter(|_| t.end.is_empty()) {
        let place = Rect::from_center_size(pos2(strip.right() - 11.0, y), Vec2::splat(14.0));
        icon(ui, place, texture, t.art.launcher);
        right = place.left() + 2.0;
    }
    let words = match phase {
        Phase::Asking(_) => "Asking",
        Phase::Asked => "Asked",
        Phase::Failed => "Failed",
        Phase::Idle if pressed.is_some() => "Update",
        Phase::Idle => t.text,
    };
    let words = text(
        ui,
        words,
        f,
        color.gamma_multiply(fresh(age)),
        right - left - if right < strip.right() - 7.0 { 4.0 } else { 0.0 },
    );
    put(ui, words, left + aside, words_y);
    put(ui, end, right, y);
    let radius = CornerRadius::same(RADIUS);
    if down {
        ui.painter().rect_filled(strip, bottom, PRESSED);
    }
    if dark > 0.0 {
        ui.painter().rect_filled(rect, radius, Color32::BLACK.gamma_multiply(0.1 * dark));
    }
    if t.mark.pending() {
        let line = Stroke::new(2.0, p.mark_line(status));
        ui.painter().rect_stroke(rect, radius, line, StrokeKind::Outside);
    } else {
        ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, p.line), StrokeKind::Inside);
    }
    touched(ui, r, RADIUS);
    if let Some(b) = t.button {
        own_focus(ui, &moved(b), RADIUS);
    }
}

impl Palette {
    /// The outline of a pending game has the colour of its chip.
    fn mark_line(&self, s: UpdateStatus) -> Color32 {
        let (fill, _, line) = self.chips[at(s)];
        if line == NONE {
            fill
        } else {
            line
        }
    }
}

/// Hover and focus of a painted control. In a contrast theme `focus_ring` does it.
fn touched(ui: &egui::Ui, r: &egui::Response, radius: u8) {
    if plain(ui) {
        return;
    }
    let p = of(ui);
    if r.has_focus() {
        let line = Stroke::new(2.0, p.text);
        ui.painter()
            .rect_stroke(r.rect.expand(2.0), CornerRadius::same(radius + 2), line, StrokeKind::Outside);
    } else if r.hovered() {
        let line = Stroke::new(1.0, p.weak);
        ui.painter()
            .rect_stroke(r.rect, CornerRadius::same(radius), line, StrokeKind::Inside);
    }
}

/// A wide card of the Overview; its second line is `card_line`.
pub struct Card<'a> {
    pub art: Art<'a>,
    pub launcher_icon: Option<egui::TextureId>,
}

pub fn card_height(ui: &egui::Ui, width: f32) -> f32 {
    let picture = if plain(ui) { 26.0 } else { (width * 215.0 / 460.0).round() };
    picture + CARD_TEXT
}

/// Returns the place of the second line.
pub fn card(ui: &egui::Ui, r: &egui::Response, c: &Card) -> Rect {
    let p = of(ui);
    let rect = r.rect;
    let under = rect.bottom() - CARD_TEXT;
    ui.painter().rect_filled(rect, RADIUS + 1, p.surface);
    let top = CornerRadius {
        nw: RADIUS + 1,
        ne: RADIUS + 1,
        sw: 0,
        se: 0,
    };
    let above = Rect::from_min_max(rect.min, pos2(rect.right(), under));
    art(ui, above, top, &c.art, Format::Wide, 1.0);
    badge(ui, rect.min + Vec2::splat(5.0), c.launcher_icon, c.art.launcher);
    let name = text(ui, c.art.name, bold(13.0), p.text, rect.width() - 20.0);
    put(ui, name, rect.left() + 10.0, under + 16.0);
    let line = Stroke::new(1.0, p.line);
    ui.painter().rect_stroke(rect, RADIUS + 1, line, StrokeKind::Inside);
    touched(ui, r, RADIUS + 1);
    Rect::from_min_max(pos2(rect.left() + 10.0, under + 31.0), pos2(rect.right() - 10.0, under + 57.0))
}

/// What is known about an update, with its sign: the first of `words` that fits,
/// else the last one, cut.
pub fn update_line(ui: &egui::Ui, rect: Rect, words: &[String]) {
    let p = of(ui);
    sign(
        ui,
        UpdateStatus::UpdateAvailable,
        rect.left(),
        rect.center().y,
        p.mark(UpdateStatus::UpdateAvailable),
    );
    let g = first_that_fits(ui, words, font(12.0), p.text, rect.width() - 19.0);
    put(ui, g, rect.left() + 19.0, rect.center().y);
}

/// A chip, a bar and what is left of a download.
pub fn updating_line(ui: &egui::Ui, rect: Rect, chip_text: &str, part: Option<f32>, left: &str) {
    let p = of(ui);
    let y = rect.center().y;
    let chip = paint_chip(ui, rect.left_center(), Mark::Status(UpdateStatus::Updating), chip_text, 22.0);
    let words = text(ui, left, font(12.0), p.weak, rect.right() - chip.right() - 8.0);
    let end = rect.right() - words.size().x;
    put(ui, words, end, y);
    let room = Rect::from_min_max(pos2(chip.right() + 8.0, y - 2.0), pos2(end - 8.0, y + 2.0));
    if let Some(part) = part.filter(|_| room.width() > 12.0) {
        bar(ui, room, part);
    }
}

fn bar(ui: &egui::Ui, track: Rect, part: f32) {
    let p = of(ui);
    let line = Stroke::new(1.0, if plain(ui) { p.line } else { NONE });
    ui.painter().rect(track, 2.0, p.raised, line, StrokeKind::Outside);
    let mut done = track;
    done.set_width(track.width() * part.clamp(0.0, 1.0));
    ui.painter().rect_filled(done, 2.0, p.mark(UpdateStatus::Updating));
}

/// How much of a download is done, 0 to 1.
pub fn progress(ui: &mut egui::Ui, part: f32) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width().min(240.0), 14.0), egui::Sense::hover());
    bar(ui, Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0)), part);
    r.widget_info(|| {
        let mut i = egui::WidgetInfo::new(egui::accesskit::Role::ProgressIndicator);
        i.value = Some((f64::from(part) * 100.0).floor());
        i
    });
    r
}

// ------------------------------------------------------------------- list
/// Left edge and width of each column of the list.
pub struct Columns {
    pub name: (f32, f32),
    launcher: f32,
    pub status: f32,
    pub download: (f32, f32),
    thumb: bool,
    /// Right edge.
    installed: Option<f32>,
    build: Option<(f32, f32)>,
    last: Option<f32>,
    /// Where the button starts.
    pub button: f32,
}

const THUMB: Vec2 = vec2(48.0, 22.0);
const BUTTON: f32 = 70.0;

impl Columns {
    pub fn new(left: f32, width: f32, thumbs: bool) -> Columns {
        // Wider, the eye loses the row between the name and the rest.
        let width = width.min(1180.0);
        let build = width >= 820.0;
        let last = width >= 620.0;
        // Only at 175 % text and more in the smallest window.
        let size = width >= 460.0;
        let thumb = if thumbs && width >= 380.0 { THUMB.x + 10.0 } else { 0.0 };
        let status = 142.0;
        let download = if build { 156.0 } else { 118.0 };
        let fixed = thumb + 26.0 + status + if size { 82.0 } else { 0.0 } + BUTTON;
        let fixed = fixed + if build { 104.0 } else { 0.0 } + if last { 66.0 } else { 0.0 };
        // What is left goes to the names, and to the download text once they have enough.
        let rest = width - fixed;
        let download = if rest < 230.0 {
            (rest - 110.0).clamp(0.0, download)
        } else {
            download
        };
        let name = (rest - download).max(60.0);
        let name_left = left + thumb;
        let launcher = name_left + name;
        let status_left = launcher + 26.0;
        let download_left = status_left + status;
        let installed = download_left + download + 70.0;
        let next = installed + 22.0;
        Columns {
            name: (name_left, name - 8.0),
            launcher,
            status: status_left,
            download: (download_left, download - 6.0),
            thumb: thumb > 0.0,
            installed: size.then_some(installed),
            build: build.then_some((next, 82.0)),
            last: last.then_some(if build { next + 94.0 } else { installed + 14.0 }),
            button: left + width - BUTTON,
        }
    }
}

pub struct Row<'a> {
    pub art: Art<'a>,
    pub launcher_icon: Option<egui::TextureId>,
    pub mark: Mark,
    pub status: &'a str,
    /// The first that fits is shown.
    pub download: &'a [String],
    pub download_is_error: bool,
    pub size: &'a str,
    pub build: &'a str,
    /// Named by `list_header`.
    pub last: &'a str,
}

/// `last`: what the last column shows.
pub fn list_header(ui: &egui::Ui, rect: Rect, c: &Columns, last: &str) {
    let p = of(ui);
    let y = rect.center().y;
    let word = |s: &str| text(ui, s, font(11.0), p.weak, f32::INFINITY);
    put(ui, word("Game"), c.name.0, y);
    put(ui, word("Status"), c.status, y);
    if c.download.1 > 40.0 {
        put(ui, word("Download"), c.download.0, y);
    }
    if let Some(right) = c.installed {
        let installed = word("Installed");
        put(ui, installed.clone(), right - installed.size().x, y);
    }
    if let Some((x, _)) = c.build {
        put(ui, word("Build"), x, y);
    }
    if let Some(x) = c.last {
        put(ui, word(last), x, y);
    }
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.line));
}

/// One game in the list; its button is added by the caller at `Columns::button`.
/// Returns the place of the status chip.
pub fn row(ui: &egui::Ui, r: &egui::Response, c: &Columns, row: &Row) -> Rect {
    let p = of(ui);
    let rect = r.rect;
    let y = rect.center().y;
    if r.hovered() && !plain(ui) {
        ui.painter().rect_filled(rect, 3.0, p.surface);
    }
    let line = Stroke::new(1.0, if plain(ui) { p.line } else { mix(p.canvas, p.line, 0.5) });
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, line);
    let thumb = Rect::from_min_size(pos2(rect.left(), y - THUMB.y / 2.0), THUMB);
    if c.thumb && (row.art.texture.is_some() || !plain(ui)) {
        art(ui, thumb, CornerRadius::same(3), &row.art, Format::Thumb, 1.0);
    }
    let name_font = if row.mark.pending() {
        bold(12.5)
    } else {
        FontId::new(12.5, semibold())
    };
    put(ui, text(ui, row.art.name, name_font, p.text, c.name.1), c.name.0, y);
    let small = Rect::from_center_size(pos2(c.launcher + 8.5, y), Vec2::splat(17.0));
    icon(ui, small, row.launcher_icon, row.art.launcher);
    let chip = paint_chip(ui, pos2(c.status, y), row.mark, row.status, 20.0);
    if c.download.1 > 40.0 {
        let color = match (row.download_is_error, row.mark.pending()) {
            (true, _) => p.error,
            (_, true) => p.text,
            _ => p.weak,
        };
        put(
            ui,
            first_that_fits(ui, row.download, font(12.5), color, c.download.1),
            c.download.0,
            y,
        );
    }
    if let Some(right) = c.installed {
        let size = text(ui, row.size, font(12.5), p.text, 84.0);
        put(ui, size.clone(), right - size.size().x, y);
    }
    if let Some((x, w)) = c.build {
        put(ui, text(ui, row.build, font(12.5), p.weak, w), x, y);
    }
    if let Some(x) = c.last {
        put(ui, text(ui, row.last, font(12.5), p.weak, 66.0), x, y);
    }
    if r.has_focus() && !plain(ui) {
        ui.painter().rect_stroke(rect, 3.0, Stroke::new(2.0, p.text), StrokeKind::Inside);
    }
    chip
}

// ------------------------------------------------------------------ chips
fn paint_chip(ui: &egui::Ui, left_center: egui::Pos2, mark: Mark, words: &str, height: f32) -> Rect {
    let p = of(ui);
    let (fill, color, line) = match mark {
        Mark::Status(s) => p.chips[at(s)],
        Mark::Quiet(_) => p.chips[3],
    };
    let g = text(ui, words, bold(12.0), color, f32::INFINITY);
    let size = vec2(g.size().x + 26.0 + 9.0, height);
    let rect = Rect::from_min_size(left_center - vec2(0.0, height / 2.0), size);
    let dashed = p.chips[at(UpdateStatus::Unknown)] == (fill, color, line) && !plain(ui);
    let border = Stroke::new(1.0, line);
    let solid = if dashed { Stroke::NONE } else { border };
    ui.painter().rect(rect, 4.0, fill, solid, StrokeKind::Inside);
    if dashed {
        let e = rect.shrink(0.5);
        let round = [e.left_top(), e.right_top(), e.right_bottom(), e.left_bottom(), e.left_top()];
        ui.painter().extend(Shape::dashed_line(&round, border, 3.0, 2.0));
    }
    sign(ui, mark.status(), rect.left() + 9.0, rect.center().y, color);
    put(ui, g, rect.left() + 26.0, rect.center().y);
    rect
}

/// The status of a game, in words on its colour.
pub fn chip(ui: &mut egui::Ui, mark: Mark, words: &str) -> egui::Response {
    let start = ui.cursor().min;
    // Painted once its place is known: a line of widgets may break before it.
    let width = text(ui, words, bold(12.0), Color32::WHITE, f32::INFINITY).size().x + 35.0;
    let (rect, r) = ui.allocate_exact_size(vec2(width, 22.0), egui::Sense::hover());
    let _ = start;
    paint_chip(ui, rect.left_center(), mark, words, 22.0);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, words));
    r
}

/// A filter: a status with its number of games. None: all of them.
pub fn pill(ui: &mut egui::Ui, status: Option<UpdateStatus>, words: &str, on: bool) -> egui::Response {
    let p = of(ui);
    let color = match status {
        _ if on => p.chosen.1,
        Some(s @ (UpdateStatus::UpdateAvailable | UpdateStatus::Updating)) => p.mark(s),
        _ => p.weak,
    };
    let left = if status.is_some() { 26.0 } else { 11.0 };
    let g = text(ui, words, if on { bold(12.0) } else { font(12.0) }, color, f32::INFINITY);
    let (rect, r) = ui.allocate_exact_size(vec2(left + g.size().x + 11.0, 26.0), egui::Sense::click());
    let fill = match (on, r.hovered()) {
        (true, _) => p.chosen.0,
        (_, true) => p.hover,
        _ => NONE,
    };
    let line = Stroke::new(1.0, if on { p.chosen.0 } else { p.line });
    ui.painter().rect(rect, 13.0, fill, line, StrokeKind::Inside);
    if let Some(s) = status {
        sign(ui, s, rect.left() + 10.0, rect.center().y, if on { color } else { p.mark(s) });
    }
    put(ui, g, rect.left() + left, rect.center().y);
    own_focus(ui, &r, 13);
    r
}

/// One of a few choices that stand next to each other.
pub fn segment(ui: &mut egui::Ui, words: &str, on: bool, first: bool, last: bool) -> egui::Response {
    let p = of(ui);
    let color = match (on, plain(ui)) {
        (true, true) => p.chosen.1,
        (true, _) => p.text,
        _ => p.weak,
    };
    let g = text(ui, words, if on { bold(12.0) } else { font(12.0) }, color, f32::INFINITY);
    let (rect, r) = ui.allocate_exact_size(vec2(g.size().x + 22.0, 26.0), egui::Sense::click());
    let (l, e) = (if first { 6 } else { 0 }, if last { 6 } else { 0 });
    let radius = CornerRadius {
        nw: l,
        sw: l,
        ne: e,
        se: e,
    };
    let fill = match (on, plain(ui), r.hovered()) {
        (true, true, _) => p.chosen.0,
        (true, ..) => p.raised,
        (_, _, true) => p.hover,
        _ => NONE,
    };
    ui.painter().rect(rect, radius, fill, Stroke::new(1.0, p.line), StrokeKind::Inside);
    put(ui, g, rect.left() + 11.0, rect.center().y);
    own_focus(ui, &r, 6);
    r
}

// ---------------------------------------------------------------- buttons
/// The button a window is about; an ordinary one in a contrast theme.
pub fn primary(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    if plain(ui) {
        return egui::Button::new(text.to_string());
    }
    let words = egui::RichText::new(text).color(of(ui).ink).font(bold(13.0));
    egui::Button::new(words).fill(accent(ui)).stroke(Stroke::NONE)
}

/// Sizes for the picture's buttons, and for a button in a list or a card.
pub fn big(b: egui::Button<'_>) -> egui::Button<'_> {
    b.min_size(vec2(96.0, 38.0))
}

pub fn small(ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding = vec2(10.0, 2.0);
    ui.spacing_mut().interact_size.y = 22.0;
    ui.style_mut().text_styles.insert(TextStyle::Button, bold(12.0));
}

/// Words that act when pressed, without a frame.
pub fn link(ui: &mut egui::Ui, words: &str) -> egui::Response {
    let p = of(ui);
    let b = egui::Button::new(egui::RichText::new(words).color(p.weak)).frame(false);
    let r = ui.add(b);
    if r.hovered() || plain(ui) {
        let y = r.rect.bottom() - 2.0;
        ui.painter().hline(r.rect.x_range(), y, Stroke::new(1.0, p.weak));
    }
    own_focus(ui, &r, 4);
    r
}

/// For a control that is only words until the pointer is on it.
pub fn flat(ui: &mut egui::Ui) {
    if plain(ui) {
        return;
    }
    let weak = of(ui).weak;
    let w = &mut ui.visuals_mut().widgets.inactive;
    (w.weak_bg_fill, w.bg_stroke, w.fg_stroke.color) = (NONE, Stroke::NONE, weak);
    ui.style_mut().text_styles.insert(TextStyle::Button, font(12.0));
}

/// `ui.add_enabled` that shows a disabled button in GrayText in a contrast theme.
pub fn button(ui: &mut egui::Ui, enabled: bool, button: egui::Button<'_>) -> egui::Response {
    let Some(p) = contrast::of(ui.ctx()).filter(|_| !enabled) else {
        let r = ui.add_enabled(enabled, button);
        own_focus(ui, &r, 6);
        return r;
    };
    let before = ui.visuals().clone();
    p.gray_out(ui.visuals_mut());
    let r = ui.add_enabled(false, button);
    *ui.visuals_mut() = before;
    r
}

/// A button that only looks disabled while `busy`: it keeps the focus, and a click
/// does not go to what lies below it. The caller ignores that click.
pub fn busy_button(ui: &mut egui::Ui, busy: bool, b: egui::Button<'_>) -> egui::Response {
    if !busy {
        return button(ui, true, b);
    }
    let (before, opacity) = (ui.visuals().clone(), ui.opacity());
    match contrast::of(ui.ctx()) {
        Some(p) => p.gray_out(ui.visuals_mut()),
        None => ui.multiply_opacity(before.disabled_alpha()),
    }
    let r = ui.add(b);
    *ui.visuals_mut() = before;
    ui.set_opacity(opacity);
    own_focus(ui, &r, 6);
    r
}

/// The Update button of a game's window: `words` for a request not sent, on its
/// way and handed over. As wide as the longest, so its neighbours stay.
pub fn request_button(ui: &mut egui::Ui, busy: bool, (phase, age): (Phase, f32), words: [&str; 3]) -> egui::Response {
    /// Between the words and a sign.
    const APART: f32 = 5.0;
    let p = of(ui);
    let width = |s: &str| text(ui, s, bold(13.0), p.text, f32::INFINITY).size().x;
    let widest = words.map(width).into_iter().fold(0.0, f32::max);
    let shown = words[match phase {
        Phase::Asking(_) => 1,
        Phase::Asked => 2,
        _ => 0,
    }];
    let half = width(shown) / 2.0;
    let color = p.text.gamma_multiply(fresh(age));
    let b = match phase {
        Phase::Asked => egui::Button::new(egui::RichText::new(shown).color(color)),
        _ => primary(ui, shown),
    };
    let r = busy_button(ui, busy, b.min_size(vec2(widest + 2.0 * (11.0 + APART) + 16.0, 0.0)));
    let (x, y) = (r.rect.center().x, r.rect.center().y);
    match phase {
        Phase::Asking(_) => {
            let color = if plain(ui) { p.text } else { p.ink };
            phase_sign(ui, phase, age, x + half + APART, y, color);
        }
        Phase::Asked => phase_sign(ui, phase, age, x - half - APART - 11.0, y, p.text),
        _ => {}
    }
    if r.is_pointer_button_down_on() && !plain(ui) {
        ui.painter().rect_filled(r.rect, 6.0, PRESSED);
    }
    r
}

/// The text field of the search.
pub fn search(ui: &mut egui::Ui, query: &mut String, hint: &str, width: f32) -> egui::Response {
    let hint = egui::RichText::new(hint).color(of(ui).weak);
    ui.add(
        egui::TextEdit::singleline(query)
            .hint_text(hint)
            .desired_width(width - 22.0)
            .margin(egui::Margin::symmetric(11, 6)),
    )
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
fn own_focus(ui: &egui::Ui, r: &egui::Response, radius: u8) {
    if r.has_focus() && !plain(ui) {
        let line = Stroke::new(2.0, of(ui).text);
        ui.painter().rect_stroke(r.rect.expand(1.0), radius, line, StrokeKind::Outside);
    }
}

// ---------------------------------------------------------------- sidebar
/// The name of the app at the top of the sidebar.
pub fn brand(ui: &mut egui::Ui, narrow: bool) -> egui::Response {
    let p = of(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), egui::Sense::hover());
    let y = rect.top() + 14.0;
    let mark = Rect::from_center_size(pos2(rect.left() + 18.0, y), Vec2::splat(20.0));
    let line = Stroke::new(1.0, if plain(ui) { p.line } else { NONE });
    ui.painter()
        .rect(mark, 5.0, if plain(ui) { p.canvas } else { accent(ui) }, line, StrokeKind::Inside);
    let c = mark.center();
    let arrow = vec![c + vec2(-3.5, -5.0), c + vec2(4.5, 0.0), c + vec2(-3.5, 5.0)];
    ui.painter().add(Shape::convex_polygon(arrow, p.ink, Stroke::NONE));
    if !narrow {
        let g = text(ui, "LaunchPilot", bold(16.0), p.text, rect.width() - 40.0);
        put(ui, g, rect.left() + 37.0, y);
    }
    r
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
    pub running: bool,
    /// Games that wait for an update or are updating; 0 for none.
    pub waiting: usize,
    /// A plain number at the end, when nothing waits.
    pub count: Option<usize>,
    pub failed: bool,
    pub selected: bool,
}

pub fn nav_item(ui: &mut egui::Ui, id: Id, item: &NavItem) -> egui::Response {
    let p = of(ui);
    let width = ui.available_width();
    let narrow = width < 100.0;
    let count = item.count.filter(|_| !narrow);
    let size = if narrow { 10.0 } else { 12.0 };
    let (number, number_font) = match count {
        _ if item.failed => ("!".into(), bold(size)),
        _ if item.waiting > 0 => (item.waiting.to_string(), bold(size)),
        Some(n) => (n.to_string(), if item.selected { bold(size) } else { font(size) }),
        None => (String::new(), font(size)),
    };
    let number = |ui: &egui::Ui, color| text(ui, &number, number_font.clone(), color, f32::INFINITY);
    let number_width = number(ui, NONE).size().x;
    let badge_size = vec2((number_width + 11.0).max(18.0), if narrow { 14.0 } else { 16.0 });
    let badge = item.failed || item.waiting > 0;
    // A long name takes a second line; it is never cut.
    let room = width - 37.0 - 8.0 - 6.0 - if badge { badge_size.x } else { number_width };
    let name = |ui: &egui::Ui, f, color| ui.painter().layout(item.name.into(), f, color, room);
    // As high as in bold, so that choosing an entry does not move the others.
    let height = if narrow { 0.0 } else { name(ui, bold(13.0), NONE).size().y + 10.0 };
    let (_, rect) = ui.allocate_space(vec2(width, height.max(32.0)));
    let r = ui.interact(rect, id, egui::Sense::click());
    let (fill, color) = match (item.selected, plain(ui)) {
        (true, true) => p.chosen,
        (true, false) => (p.raised, p.text),
        _ if r.hovered() => (p.raised, p.text),
        _ => (NONE, p.weak),
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    if item.selected {
        let mark = Rect::from_min_size(pos2(rect.left() - 8.0, rect.center().y - 9.0), vec2(3.0, 18.0));
        ui.painter().rect_filled(mark, 1.0, accent(ui));
    }
    let y = rect.center().y;
    let center = pos2(if narrow { rect.center().x } else { rect.left() + 18.0 }, y);
    match item.icon {
        NavIcon::Glyph(g) => glyph(ui, g, center, color),
        NavIcon::Launcher(t, name) => icon(ui, Rect::from_center_size(center, Vec2::splat(LAUNCHER_ICON)), t, name),
    }
    if item.running {
        let behind = if fill == NONE { p.surface } else { fill };
        let dot = center + Vec2::splat(LAUNCHER_ICON / 2.0 - 0.5);
        ui.painter()
            .circle(dot, 4.5, p.mark(UpdateStatus::UpToDate), Stroke::new(2.0, behind));
    }
    // In a narrow sidebar the number stands on the corner of the icon.
    let (edge, middle) = if narrow {
        (rect.right(), rect.top() + 8.0)
    } else {
        (rect.right() - 8.0, y)
    };
    if badge {
        let (fill, color, line) = if item.failed { (p.error, p.surface, NONE) } else { p.chips[0] };
        let badge = Rect::from_min_size(pos2(edge - badge_size.x, middle - badge_size.y / 2.0), badge_size);
        ui.painter().rect(badge, 8.0, fill, Stroke::new(1.0, line), StrokeKind::Inside);
        put(ui, number(ui, color), badge.center().x - number_width / 2.0, middle);
    } else if count.is_some() {
        put(ui, number(ui, color), edge - number_width, middle);
    }
    if !narrow {
        let f = if item.selected { bold(13.0) } else { font(13.0) };
        put(ui, name(ui, f, color), rect.left() + 37.0, y);
    }
    own_focus(ui, &r, 6);
    r
}

// --------------------------------------------------------------- overview
/// The picture behind the Overview's title: darker at the left, where the text
/// stands, and at the bottom, where it ends in the page. Then a breath of the
/// accent below it. `page` is all there is to see of it.
pub fn hero(ui: &egui::Ui, rect: Rect, texture: Option<&egui::TextureHandle>, name: &str) -> Shape {
    let p = of(ui);
    if plain(ui) {
        return Shape::Noop;
    }
    let mut out = Vec::new();
    match texture {
        Some(t) => out.push(picture(rect, CornerRadius::ZERO, t, vec2(0.5, BANNER_FOCUS), 1.0)),
        None if name.is_empty() => out.push(slope(rect, CornerRadius::ZERO, DARK.raised, DARK.canvas)),
        None => {
            let h = hue(name);
            out.push(name_slope(rect, CornerRadius::ZERO, name));
            let first: String = name.chars().next().map_or(String::new(), |c| c.to_uppercase().collect());
            let color = hsl(h, 0.40, 0.70).gamma_multiply(0.13);
            let g = text(ui, &first, bold(260.0), color, f32::INFINITY);
            let at = pos2(rect.right() - g.size().x - 60.0, rect.center().y - g.size().y / 2.0);
            out.push(egui::epaint::TextShape::new(at, g, color).into());
        }
    }
    let dark = |part: f32| DARK.canvas.gamma_multiply(part);
    let mut from = rect.left();
    for (to, a, b) in [(0.30, 0.94, 0.80), (0.68, 0.80, 0.0)] {
        // The text keeps its dark ground where the picture is narrow.
        let to = (rect.left() + rect.width() * to).max(from + (HERO_TEXT + HERO_LEFT) * to);
        let part = Rect::from_min_max(pos2(from, rect.top()), pos2(to.min(rect.right()), rect.bottom()));
        out.push(fade(part, [dark(a), dark(b), dark(a), dark(b)]));
        from = part.right();
    }
    let low = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 96.0), rect.max);
    // In the light theme the page below is another colour: the picture just ends.
    let end = if p == DARK { p.canvas } else { dark(0.75) };
    out.push(fade(low, [NONE, NONE, end, end]));
    let below = Rect::from_min_size(rect.left_bottom(), vec2(rect.width(), 200.0));
    let tint = mix(p.canvas, accent(ui), 0.13);
    out.push(fade(below, [tint, tint, p.canvas, p.canvas]));
    Shape::Vec(out)
}

/// The name of a game as its own lettering.
pub fn logo(ui: &mut egui::Ui, texture: &egui::TextureHandle) -> egui::Response {
    let size = texture.resolution_vec2();
    let shown = (LOGO / size).min_elem();
    let (rect, r) = ui.allocate_exact_size(size * shown, egui::Sense::hover());
    ui.painter().image(texture.id(), rect, whole(), Color32::WHITE);
    r.widget_info(|| egui::WidgetInfo::new(egui::accesskit::Role::Image));
    r
}

/// Wide picture at the top of a game's own window. Returns its place.
pub fn banner(ui: &mut egui::Ui, a: &Art) -> Rect {
    if plain(ui) {
        return Rect::NOTHING;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 140.0), egui::Sense::hover());
    let radius = CornerRadius::same(RADIUS);
    match a.texture {
        Some(t) => drop(ui.painter().add(picture(rect, radius, t, vec2(0.5, BANNER_FOCUS), 1.0))),
        None => art(ui, rect, radius, a, Format::Wide, 1.0),
    }
    rect
}

pub fn status_word(s: UpdateStatus) -> &'static str {
    match s {
        UpdateStatus::Updating => "Updating",
        s => status_label(s),
    }
}

// ------------------------------------------------------------------ folds
/// Disclosure triangle; `to` is where it points.
fn chevron(ui: &egui::Ui, c: egui::Pos2, to: Vec2, color: Color32) {
    let (tip, side) = (to * 2.0, to.rot90() * 4.0);
    let points = vec![c - tip + side, c + tip, c - tip - side];
    ui.painter().add(Shape::line(points, Stroke::new(1.5, color)));
}

/// A button with an arrow up or down.
pub fn arrow(ui: &mut egui::Ui, enabled: bool, up: bool) -> egui::Response {
    let r = button(ui, enabled, egui::Button::new("").min_size(vec2(28.0, 24.0)));
    let p = of(ui);
    let color = match contrast::of(ui.ctx()) {
        _ if enabled => p.text,
        Some(c) => c.gray_text,
        None => mix(p.surface, p.weak, 0.5),
    };
    chevron(ui, r.rect.center(), if up { Vec2::UP } else { Vec2::DOWN }, color);
    r
}

/// A launcher's icon in a line of widgets.
pub fn launcher_icon(ui: &mut egui::Ui, texture: Option<egui::TextureId>, name: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(LAUNCHER_ICON), egui::Sense::hover());
    icon(ui, rect, texture, name);
}

/// A header that shows or hides what is under it.
pub fn fold_header(ui: &mut egui::Ui, id: Id, label: &str, open: bool) -> egui::Response {
    let p = of(ui);
    let g = text(ui, label, font(13.0), p.weak, ui.available_width() - 28.0);
    let (_, rect) = ui.allocate_space(vec2(g.size().x + 28.0, 24.0));
    let r = ui.interact(rect, id, egui::Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    chevron(
        ui,
        pos2(rect.left() + 8.0, rect.center().y),
        if open { Vec2::DOWN } else { Vec2::RIGHT },
        p.weak,
    );
    put(ui, g, rect.left() + 20.0, rect.center().y);
    own_focus(ui, &r, 4);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Holds for any palette put in place of these two.
    #[test]
    fn text_colours_reach_wcag_aa_on_their_backgrounds() {
        for p in [DARK, LIGHT] {
            for bg in [p.canvas, p.surface, p.raised, p.hover, p.field] {
                for (name, c) in [("text", p.text), ("weak", p.weak)] {
                    assert!(contrast_ratio(c, bg) >= 4.5, "{name} on {bg:?}: {}", contrast_ratio(c, bg));
                }
            }
            for bg in [p.canvas, p.surface, p.raised] {
                assert!(contrast_ratio(p.error, bg) >= 4.5, "{bg:?}");
                p.marks
                    .iter()
                    .for_each(|m| assert!(contrast_ratio(*m, bg) >= 4.5, "{m:?} on {bg:?}"));
            }
            for (fill, text, _) in p.chips {
                assert!(contrast_ratio(text, fill) >= 4.5, "{text:?} on {fill:?}");
            }
            assert!(contrast_ratio(p.chosen.1, p.chosen.0) >= 4.5);
            let mark = contrast_ratio(p.text, p.boxes());
            assert!(contrast_ratio(p.boxes(), p.surface) >= 3.0 && mark >= 3.0, "{mark}");
        }
    }

    /// Any picture may decide the accent, so any hue has to carry the dark text.
    #[test]
    fn dark_text_fits_on_every_accent() {
        for h in 0..360 {
            for s in [0.45, 0.55, 0.85] {
                let c = carrying_ink(h as f32, s);
                assert!(contrast_ratio(INK, c) >= 4.5, "{h} {s}: {}", contrast_ratio(INK, c));
            }
            // A game's name on the colours made from it.
            for l in [(0.34, 0.25), (0.30, 0.11)] {
                assert!(contrast_ratio(DARK.text, hsl(h as f32, l.0, l.1)) >= 4.5, "{h}");
                assert!(contrast_ratio(hsl(h as f32, 0.30, 0.78), hsl(h as f32, l.0, l.1)) >= 4.5, "{h}");
            }
        }
        assert!(contrast_ratio(INK, PLAIN_ACCENT) >= 4.5);
    }

    #[test]
    fn the_accent_is_the_strongest_hue_at_a_fixed_lightness() {
        let orange = [[230u8, 120, 20]; 60];
        let blue = [[30u8, 60, 200]; 20];
        let gray = [[128u8, 128, 128]; 400];
        let all = orange.into_iter().chain(blue).chain(gray);
        let c = accent_of(all).unwrap();
        assert!(c.r() > c.g() && c.g() > c.b(), "{c:?}");
        let [r, g, b, _] = c.to_array().map(f32::from);
        let lightness = (r.max(g).max(b) + r.min(g).min(b)) / 510.0;
        assert!((lightness - 0.64).abs() < 0.01, "{lightness}");
        assert_eq!(accent_of(gray.into_iter()), None);
        // Checked against the script of the mockup.
        assert_eq!(hsl(210.0, 0.34, 0.25), Color32::from_rgb(42, 64, 85));
    }

    /// Both weights, and the letters of the languages the games' names use most.
    #[test]
    fn the_fonts_have_both_weights_and_central_european_letters() {
        let ctx = egui::Context::default();
        apply(&ctx, None, true);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let width = |f| ui.painter().layout_no_wrap("Update čšžľ".into(), f, INK).size().x;
            assert!(width(bold(40.0)) > width(font(40.0)) + 5.0);
            let plex = |c| ui.ctx().fonts_mut(|f| f.has_glyph(&font(13.0), c));
            assert!("čšžľŕäôő–…·".chars().all(plex));
        });
        out.textures_delta.clear();
        assert!(FONT_LICENCE.contains("SIL OPEN FONT LICENSE") && FONT_LICENCE.contains("IBM Corp."));
    }

    #[test]
    fn east_asian_names_are_drawn_with_the_fonts_of_windows() {
        // Each alone: a font that is there already is used for the next one too.
        for name in ["검은사막", "ゼルダの伝説", "原神", "黑神話：悟空", "崩坏：星穹铁道"] {
            let ctx = egui::Context::default();
            apply(&ctx, None, true);
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let found = || ui.ctx().fonts(|f| f.discovered_fonts().len());
                let has = |f: &FontId, s: &str| ui.ctx().fonts_mut(|x| x.has_glyphs(f, s));
                has(&font(13.0), "Update čšžľ Ведьмак ™");
                assert_eq!(found(), 0, "nothing is read without need");
                assert!(has(&font(13.0), name), "{name}");
                assert!(has(&bold(13.0), name), "{name}");
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn a_wide_list_keeps_its_columns_together() {
        let c = Columns::new(0.0, 1700.0, true);
        assert!(c.status - c.name.0 < 520.0 && c.button < 1180.0);
        assert_eq!(Columns::new(0.0, 900.0, true).button, 900.0 - BUTTON);
        assert_eq!(Columns::new(5.0, 900.0, false).name.0, 5.0, "no gap where a picture would be");
    }

    #[test]
    fn a_value_that_turns_round_goes_on_from_where_it_is() {
        let ctx = egui::Context::default();
        apply(&ctx, None, true);
        let at = |time: f64, to: f32| {
            let mut value = 0.0;
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| value = glide(ui.ctx(), Id::unique("x"), to, 0.2, easing::cubic_out));
            out.textures_delta.clear();
            value
        };
        assert_eq!(at(1.0, 0.0), 0.0, "nothing moves the first time");
        assert_eq!(at(2.0, 1.0), 0.0);
        let half = at(2.1, 1.0);
        assert!((half - 0.875).abs() < 0.01, "{half}");
        assert_eq!(at(2.1, 0.0), half);
        assert!((0.05..half).contains(&at(2.15, 0.0)));
        assert_eq!(at(2.31, 0.0), 0.0);
        apply(&ctx, None, false);
        assert_eq!(at(3.0, 1.0), 1.0, "at once");
    }

    #[test]
    fn animations_can_be_turned_off_and_on_again() {
        let ctx = egui::Context::default();
        let moving = || (ctx.global_style().animation_time, ctx.global_style().scroll_animation);
        let before = moving();
        assert!(before.0 > 0.0);
        for (on, expected) in [(true, before), (false, (0.0, egui::style::ScrollAnimation::none())), (true, before)] {
            apply(&ctx, None, on);
            assert_eq!(moving(), expected);
        }
    }
}
