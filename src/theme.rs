//! Duskshot's colour themes. Light is egui's own, and Dark is egui's with brighter text;
//! System is whichever of those Windows uses. Twilight is a dark theme of deep aubergine
//! surfaces with lavender accents, and the default.

use eframe::egui::{self, Color32, Stroke, Theme, Visuals};

use crate::settings::ThemeSetting;

/// The six Twilight colours.
pub const BACKGROUND: Color32 = Color32::from_rgb(0x17, 0x15, 0x22);
pub const SURFACE: Color32 = Color32::from_rgb(0x25, 0x21, 0x37);
pub const ACCENT: Color32 = Color32::from_rgb(0xA9, 0x9B, 0xFF);
pub const TEXT: Color32 = Color32::from_rgb(0xF4, 0xF1, 0xFA);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(0xB8, 0xB0, 0xCA);
/// What is drawn on the accent colour: selected buttons, selected text.
pub const ON_ACCENT: Color32 = BACKGROUND;

// Shades between them for borders and the states of a control, and two signal colours
// that sit well on the surfaces: a soft rose for errors and a warm sand for warnings.
const BORDER: Color32 = Color32::from_rgb(0x3A, 0x34, 0x54);
const BORDER_STRONG: Color32 = Color32::from_rgb(0x5B, 0x53, 0x80);
const HOVER: Color32 = Color32::from_rgb(0x32, 0x2C, 0x49);
const PRESSED: Color32 = Color32::from_rgb(0x3D, 0x36, 0x59);
const ERROR: Color32 = Color32::from_rgb(0xFF, 0x8F, 0xA3);
const WARNING: Color32 = Color32::from_rgb(0xF2, 0xC8, 0x79);

/// Use `setting` for every window of this egui context. Cheap to call every frame.
pub fn apply(ctx: &egui::Context, setting: ThemeSetting) {
    let id = egui::Id::unique("duskshot-theme");
    if ctx.data(|d| d.get_temp::<ThemeSetting>(id)) == Some(setting) {
        return;
    }
    // Twilight takes the place of the dark theme, so the others must build Dark again.
    let mut dark = Visuals::dark();
    dark.text_options = ctx.style_of(Theme::Dark).visuals.text_options;
    if setting == ThemeSetting::Twilight {
        twilight(&mut dark);
    } else {
        bright_text(&mut dark);
    }
    ctx.set_visuals_of(Theme::Dark, dark);
    ctx.set_theme(egui::ThemePreference::from(setting));
    ctx.data_mut(|d| d.insert_temp(id, setting));
}

/// The theme the native window frame (title bar) should use for `setting`.
pub fn window_theme(setting: ThemeSetting) -> egui::SystemTheme {
    match setting {
        ThemeSetting::Twilight | ThemeSetting::Dark => egui::SystemTheme::Dark,
        ThemeSetting::Light => egui::SystemTheme::Light,
        ThemeSetting::System => egui::SystemTheme::SystemDefault,
    }
}

/// The button for what a dialog is for (Save, Copy), filled with the theme's selection
/// colour so it stands out from the others.
pub fn accept(ui: &mut egui::Ui, enabled: bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    let selection = ui.visuals().selection;
    filled(ui, enabled, text, selection.bg_fill, selection.stroke.color)
}

/// The button for a dialog whose action throws work away (Discard), filled with the
/// theme's error colour so it reads as a warning.
pub fn danger(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    let error = ui.visuals().error_fg_color;
    filled(ui, true, text, error, Color32::from_gray(16))
}

/// A button filled with `fill`, labelled in `on`. A deep fill (egui's Dark selection and
/// its pure red errors) is lightened, with dark text on it, so the button still reads as
/// bright. A disabled one is left as an ordinary button, so it doesn't look clickable.
fn filled(ui: &mut egui::Ui, enabled: bool, text: impl Into<egui::WidgetText>, fill: Color32, on: Color32) -> egui::Response {
    if !enabled {
        return ui.add_enabled(false, egui::Button::new(text));
    }
    let (fill, on) = if fill.intensity() < 0.45 {
        (fill.lerp_to_gamma(Color32::WHITE, 0.4), Color32::from_gray(16))
    } else {
        (fill, on)
    };
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (state, shade) in [
            (&mut w.inactive, fill),
            (&mut w.hovered, fill.lerp_to_gamma(Color32::WHITE, 0.15)),
            (&mut w.active, fill.lerp_to_gamma(Color32::BLACK, 0.15)),
        ] {
            state.weak_bg_fill = shade;
            state.bg_fill = shade;
            state.bg_stroke = Stroke::new(1.0, shade);
            state.fg_stroke.color = on;
        }
        ui.button(text)
    })
    .inner
}

/// The button that backs out of a dialog (Cancel, Close, Keep editing): the theme's
/// own button with its colour drained to grey, so it reads as the way back while its text
/// stays as easy to read as any other.
pub fn cancel(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.weak_bg_fill = desaturate(state.weak_bg_fill);
            state.bg_fill = desaturate(state.bg_fill);
            state.bg_stroke.color = desaturate(state.bg_stroke.color);
            state.fg_stroke.color = desaturate(state.fg_stroke.color);
        }
        ui.button(text)
    })
    .inner
}

/// `c` halfway to the grey of the same brightness.
fn desaturate(c: Color32) -> Color32 {
    let grey = Color32::from_gray((c.intensity() * 255.0).round() as u8);
    c.lerp_to_gamma(grey, 0.5)
}

/// egui's dark theme with text as light as Twilight's, in plain grey, in place of its own
/// mid greys, which are hard to read. A hovered control keeps that text, its hover showing
/// in its background, so it never dims under the mouse. Pressed stays egui's white, which is
/// also what strong text (headings) is drawn in, so headings still stand out.
fn bright_text(v: &mut Visuals) {
    let text = Color32::from_gray((TEXT.intensity() * 255.0).round() as u8);
    let weak = Color32::from_gray((TEXT_WEAK.intensity() * 255.0).round() as u8);
    v.weak_text_color = Some(weak);
    let w = &mut v.widgets;
    for state in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.open] {
        state.fg_stroke.color = text;
    }
}

fn twilight(v: &mut Visuals) {
    v.panel_fill = BACKGROUND;
    // Floating bars (the toolbar, popups) sit one step above the panels.
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.extreme_bg_color = BACKGROUND;
    v.faint_bg_color = SURFACE;
    v.code_bg_color = SURFACE;
    v.weak_text_color = Some(TEXT_WEAK);
    v.hyperlink_color = ACCENT;
    v.error_fg_color = ERROR;
    v.warn_fg_color = WARNING;
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, ON_ACCENT);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BACKGROUND;
    w.noninteractive.weak_bg_fill = BACKGROUND;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.bg_fill = SURFACE;
    w.inactive.weak_bg_fill = SURFACE;
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    w.active.bg_fill = PRESSED;
    w.active.weak_bg_fill = PRESSED;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(2.0, TEXT);
    w.open.bg_fill = SURFACE;
    w.open.weak_bg_fill = SURFACE;
    w.open.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    w.open.fg_stroke = Stroke::new(1.0, TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twilight_replaces_dark_and_the_others_bring_back_brighter_dark() {
        let ctx = egui::Context::default();
        let dark = || ctx.style_of(Theme::Dark).visuals.clone();
        let stock = dark().panel_fill;
        let bright = Color32::from_gray((TEXT.intensity() * 255.0).round() as u8);
        apply(&ctx, ThemeSetting::Twilight);
        assert_eq!(dark().panel_fill, BACKGROUND);
        assert_eq!(dark().text_color(), TEXT);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::Dark);
        apply(&ctx, ThemeSetting::Dark);
        assert_eq!(dark().panel_fill, stock);
        assert_eq!(dark().text_color(), bright);
        assert_eq!(dark().widgets.hovered.fg_stroke.color, bright);
        assert_eq!(dark().strong_text_color(), Color32::WHITE);
        apply(&ctx, ThemeSetting::Twilight);
        apply(&ctx, ThemeSetting::System);
        assert_eq!(dark().panel_fill, stock);
        assert_eq!(dark().text_color(), bright);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::System);
    }
}
