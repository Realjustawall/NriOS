use eframe::egui::{self, Color32, RichText, Stroke};

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_ink: Color32,
    pub error: Color32,
}

impl Theme {
    pub fn new(light: bool, accent: [u8; 3]) -> Self {
        let mut theme = if light {
            Self {
                background: rgb(243, 246, 245),
                panel: rgb(253, 254, 253),
                raised: rgb(234, 241, 238),
                line: rgb(201, 218, 210),
                text: rgb(23, 38, 35),
                muted: rgb(71, 94, 88),
                accent: Color32::BLACK,
                accent_ink: Color32::WHITE,
                error: rgb(161, 37, 57),
            }
        } else {
            Self {
                background: rgb(12, 19, 21),
                panel: rgb(18, 27, 30),
                raised: rgb(26, 39, 43),
                line: rgb(43, 61, 64),
                text: rgb(232, 242, 240),
                muted: rgb(156, 179, 179),
                accent: Color32::WHITE,
                accent_ink: Color32::BLACK,
                error: rgb(255, 143, 157),
            }
        };
        let chosen = rgb(accent[0], accent[1], accent[2]);
        theme.accent = if light {
            rgb(accent[0] / 3, accent[1] / 3, accent[2] / 3)
        } else {
            chosen
        };
        theme
    }

    pub fn apply(self, ctx: &egui::Context, light: bool, scale: f32) {
        let mut style = egui::Style::default();
        style.visuals = if light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        };
        style.visuals.override_text_color = Some(self.text);
        style.visuals.panel_fill = self.panel;
        style.visuals.window_fill = self.panel;
        style.visuals.extreme_bg_color = self.background;
        style.visuals.faint_bg_color = self.raised;
        style.visuals.selection.bg_fill = self.accent.gamma_multiply(if light { 0.3 } else { 0.4 });
        style.visuals.widgets.inactive.bg_fill = self.raised;
        style.visuals.widgets.inactive.weak_bg_fill = self.raised;
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.line);
        style.visuals.widgets.hovered.bg_fill = self.line;
        style.visuals.widgets.hovered.weak_bg_fill = self.line;
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.muted);
        style.visuals.widgets.active.bg_fill = self.line;
        style.visuals.widgets.active.weak_bg_fill = self.line;
        style.visuals.hyperlink_color = self.accent;
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(13.0, 7.0);
        ctx.set_style(style);
        ctx.set_zoom_factor(scale);
    }

    pub fn muted(self, text: impl Into<String>) -> RichText {
        RichText::new(text).color(self.muted)
    }

    pub fn action(self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text).strong().color(self.accent_ink)).fill(self.accent)
    }

    pub fn card(self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.panel)
            .stroke(Stroke::new(1.0_f32, self.line))
            .corner_radius(8)
            .inner_margin(15)
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
