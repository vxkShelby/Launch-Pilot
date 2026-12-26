//! Windows contrast themes ("High Contrast"): while one is on, every colour of
//! the window comes from the system palette. The mapping is plain data, tested
//! without Windows; `read` and `watch` are the only Windows calls.
//!
//! Text, buttons and fields all use the WindowText on Window pair, so nothing can
//! end up as button text on a window background. ButtonFace and ButtonText are
//! therefore not used.

use eframe::egui::{self, Color32, Id, Stroke, Visuals};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The system colours in use, named after their GetSysColor index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Palette {
    pub window: Color32,
    pub window_text: Color32,
    pub highlight: Color32,
    pub highlight_text: Color32,
    pub gray_text: Color32,
    pub hot_light: Color32,
}

/// The palette while a contrast theme is on.
pub type Current = Arc<Mutex<Option<Palette>>>;

/// COLORREF is 0x00BBGGRR.
fn from_colorref(c: u32) -> Color32 {
    let [r, g, b, _] = c.to_le_bytes();
    Color32::from_rgb(r, g, b)
}

impl Palette {
    pub fn visuals(&self) -> Visuals {
        let dark = self.window.intensity() < 0.5;
        let mut v = if dark { Visuals::dark() } else { Visuals::light() };
        v.weak_text_color = Some(self.window_text); // GrayText means disabled
        v.hyperlink_color = self.hot_light;
        v.warn_fg_color = self.window_text;
        v.error_fg_color = self.window_text;
        v.faint_bg_color = self.window;
        v.extreme_bg_color = self.window;
        v.code.bg_color = self.window;
        v.window_fill = self.window;
        v.panel_fill = self.window;
        v.window_stroke = Stroke::new(1.0, self.window_text);
        v.window_shadow = egui::Shadow::NONE;
        v.popup_shadow = egui::Shadow::NONE;
        v.text_cursor.stroke.color = self.window_text;
        v.selection.bg_fill = self.highlight;
        v.selection.stroke = Stroke::new(1.0, self.highlight_text);
        v.disabled_alpha = 1.0; // `gray_out` colours disabled controls instead
        let w = &mut v.widgets;
        for (state, border) in [
            (&mut w.noninteractive, Stroke::new(1.0, self.window_text)),
            (&mut w.inactive, Stroke::new(1.0, self.window_text)),
            (&mut w.hovered, Stroke::new(2.0, self.highlight)),
            (&mut w.active, Stroke::new(2.0, self.highlight)),
            (&mut w.open, Stroke::new(1.0, self.window_text)),
        ] {
            state.bg_fill = self.window;
            state.weak_bg_fill = self.window;
            state.bg_stroke = border;
            state.fg_stroke.color = self.window_text;
        }
        v
    }

    /// Everything drawn with these visuals looks disabled.
    pub fn gray_out(&self, v: &mut Visuals) {
        v.override_text_color = Some(self.gray_text);
        v.weak_text_color = Some(self.gray_text);
        let w = &mut v.widgets;
        for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            state.bg_stroke.color = self.gray_text;
            state.fg_stroke.color = self.gray_text;
        }
    }
}

/// Makes `palette` (None: no contrast theme) the one `of` returns.
pub fn set(ctx: &egui::Context, palette: Option<Palette>) {
    ctx.data_mut(|d| d.insert_temp(Id::NULL, palette));
}

pub fn of(ctx: &egui::Context) -> Option<Palette> {
    ctx.data(|d| d.get_temp::<Option<Palette>>(Id::NULL)).flatten()
}

/// "Show animations in Windows".
pub type Animations = Arc<AtomicBool>;

/// Reads the palette and the animations setting now and keeps them current; `changed` is called on a worker thread.
// shortcut: asks once a second, because eframe does not pass WM_SETTINGCHANGE on;
// use the message if it ever does.
pub fn watch(changed: impl Fn() + Send + 'static) -> (Current, Animations) {
    let current: Current = Arc::new(Mutex::new(read()));
    let animations = Arc::new(AtomicBool::new(animations_on()));
    let shared = (current.clone(), animations.clone());
    // Without this thread both just stay as they were at the start.
    let _ = std::thread::Builder::new().name("contrast".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let (palette, on) = (read(), animations_on());
        let Ok(mut known) = shared.0.lock() else { return };
        let moved = shared.1.swap(on, Ordering::Relaxed) != on;
        if moved || *known != palette {
            *known = palette;
            drop(known);
            changed();
        }
    });
    (current, animations)
}

/// The system palette, if a contrast theme is on.
fn read() -> Option<Palette> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetSysColor, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    };
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST};
    let size = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    // SAFETY: `hc` is a plain struct of the size given in both places; it only
    // receives values, and its string pointer is not used.
    let on = unsafe {
        let mut hc: HIGHCONTRASTW = std::mem::zeroed();
        hc.cbSize = size;
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, (&raw mut hc).cast(), 0) != 0 && hc.dwFlags & HCF_HIGHCONTRASTON != 0
    };
    // SAFETY: takes an index, returns a number.
    let color = |index| from_colorref(unsafe { GetSysColor(index) });
    on.then(|| Palette {
        window: color(COLOR_WINDOW),
        window_text: color(COLOR_WINDOWTEXT),
        highlight: color(COLOR_HIGHLIGHT),
        highlight_text: color(COLOR_HIGHLIGHTTEXT),
        gray_text: color(COLOR_GRAYTEXT),
        hot_light: color(COLOR_HOTLIGHT),
    })
}

/// Asks Windows; on if it does not answer.
fn animations_on() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on: i32 = 1;
    // SAFETY: this action writes one BOOL to the address given.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    on != 0
}

/// Six colours that appear nowhere else.
#[cfg(test)]
pub const TEST_PALETTE: Palette = Palette {
    window: Color32::from_rgb(1, 2, 3),
    window_text: Color32::from_rgb(250, 251, 252),
    highlight: Color32::from_rgb(11, 222, 233),
    highlight_text: Color32::from_rgb(4, 5, 6),
    gray_text: Color32::from_rgb(121, 232, 123),
    hot_light: Color32::from_rgb(244, 245, 7),
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colorref_is_blue_green_red() {
        assert_eq!(from_colorref(0x00_33_22_11), Color32::from_rgb(0x11, 0x22, 0x33));
    }

    #[test]
    fn the_base_follows_the_window_colour_and_disabled_differs_from_text() {
        let dark = TEST_PALETTE;
        let light = Palette {
            window: Color32::WHITE,
            window_text: Color32::BLACK,
            ..dark
        };
        assert!(dark.visuals().dark_mode && !light.visuals().dark_mode);
        let mut v = light.visuals();
        assert_eq!(
            (v.text_color(), v.weak_text_color(), v.strong_text_color()),
            (Color32::BLACK, Color32::BLACK, Color32::BLACK)
        );
        assert_eq!(
            (v.selection.bg_fill, v.selection.stroke.color),
            (light.highlight, light.highlight_text)
        );
        light.gray_out(&mut v);
        assert_eq!(
            (v.text_color(), v.widgets.inactive.text_color()),
            (light.gray_text, light.gray_text)
        );
    }
}
