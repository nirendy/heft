use crate::tr;
use egui::{
    Color32, CornerRadius, FontDefinitions, FontFamily, FontId, Stroke, Style, TextStyle,
    ThemePreference, Visuals,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeKind {
    #[default]
    Obsidian,
    Hazelnut,
    MidnightNeon,
    Dracula,
    Nord,
    CrispLight,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 6] = [
        ThemeKind::Obsidian,
        ThemeKind::Hazelnut,
        ThemeKind::MidnightNeon,
        ThemeKind::Dracula,
        ThemeKind::Nord,
        ThemeKind::CrispLight,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ThemeKind::Obsidian => tr!(obsidian),
            ThemeKind::Hazelnut => tr!(hazelnut),
            ThemeKind::MidnightNeon => tr!(midnight_neon),
            ThemeKind::Dracula => tr!(dracula),
            ThemeKind::Nord => tr!(nord),
            ThemeKind::CrispLight => tr!(crisp_light),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub kind: ThemeKind,
    pub name: &'static str,
    pub dark: bool,
    pub bg_top: Color32,
    pub bg_bottom: Color32,
    pub surface: Color32,
    pub surface_hi: Color32,
    pub stroke: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub accent2: Color32,
    pub danger: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub wheel: &'static [[u8; 3]],
    pub neutral: Color32,
    pub depth_light: f32,
}

const INK: Color32 = c(0x0B, 0x0D, 0x12);

const fn c(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub fn theme_for(kind: ThemeKind) -> Theme {
    match kind {
        ThemeKind::Obsidian => Theme {
            kind,
            name: tr!(obsidian),
            dark: true,
            bg_top: c(0x11, 0x13, 0x18),
            bg_bottom: c(0x09, 0x0A, 0x0E),
            surface: c(0x17, 0x1A, 0x22),
            surface_hi: c(0x21, 0x25, 0x31),
            stroke: c(0x2A, 0x2F, 0x3E),
            text: c(0xED, 0xF0, 0xF6),
            text_dim: c(0x95, 0x9E, 0xB2),
            text_faint: c(0x7F, 0x89, 0x9E),
            accent: c(0x5B, 0x8F, 0xF9),
            accent2: c(0x9D, 0x73, 0xF7),
            danger: c(0xE8, 0x5A, 0x6B),
            ok: c(0x3D, 0xC4, 0x87),
            warn: c(0xEB, 0xAC, 0x42),
            wheel: &[
                [0x3E, 0x7B, 0xFA],
                [0x76, 0x64, 0xF2],
                [0xA8, 0x55, 0xE7],
                [0xD9, 0x48, 0x9A],
                [0xE5, 0x53, 0x68],
                [0xEC, 0x7A, 0x3A],
                [0xD9, 0xA6, 0x32],
                [0x35, 0xB5, 0x77],
                [0x26, 0xAC, 0x9F],
                [0x2C, 0x9C, 0xD8],
            ],
            neutral: c(0x49, 0x50, 0x60),
            depth_light: -0.025,
        },
        ThemeKind::Hazelnut => Theme {
            kind,
            name: tr!(hazelnut),
            dark: true,
            bg_top: c(0x1C, 0x15, 0x26),
            bg_bottom: c(0x12, 0x0D, 0x19),
            surface: c(0x25, 0x1C, 0x33),
            surface_hi: c(0x31, 0x26, 0x43),
            stroke: c(0x3E, 0x31, 0x54),
            text: c(0xF3, 0xEE, 0xF9),
            text_dim: c(0xB1, 0xA4, 0xC4),
            text_faint: c(0x94, 0x87, 0xAC),
            accent: c(0x8C, 0x6B, 0xFA),
            accent2: c(0xE8, 0x74, 0xB8),
            danger: c(0xE3, 0x4B, 0x62),
            ok: c(0x52, 0xC9, 0x7C),
            warn: c(0xEB, 0xA4, 0x44),
            wheel: &[
                [0x46, 0x6F, 0xEB],
                [0x82, 0x55, 0xED],
                [0xC2, 0x4D, 0xDB],
                [0xE6, 0x50, 0x96],
                [0xE8, 0x6D, 0x56],
                [0xE5, 0xA3, 0x3E],
                [0xA4, 0xCF, 0x4A],
                [0x3E, 0xC4, 0x6E],
                [0x2F, 0xB8, 0xA4],
                [0x3C, 0xA8, 0xE6],
            ],
            neutral: c(0x5D, 0x52, 0x73),
            depth_light: -0.025,
        },
        ThemeKind::MidnightNeon => Theme {
            kind,
            name: tr!(midnight_neon),
            dark: true,
            bg_top: c(0x0B, 0x0F, 0x1D),
            bg_bottom: c(0x05, 0x07, 0x0F),
            surface: c(0x13, 0x19, 0x2D),
            surface_hi: c(0x1C, 0x25, 0x3F),
            stroke: c(0x25, 0x31, 0x52),
            text: c(0xE8, 0xF1, 0xFF),
            text_dim: c(0x94, 0xA5, 0xC6),
            text_faint: c(0x7A, 0x8A, 0xB0),
            accent: c(0x12, 0xC2, 0xE9),
            accent2: c(0xE5, 0x39, 0xC2),
            danger: c(0xEE, 0x42, 0x66),
            ok: c(0x32, 0xD2, 0x92),
            warn: c(0xF5, 0xB7, 0x27),
            wheel: &[
                [0x1A, 0xB8, 0xE5],
                [0x36, 0x74, 0xEC],
                [0x76, 0x46, 0xEB],
                [0xB9, 0x3A, 0xE3],
                [0xE0, 0x3C, 0xB5],
                [0xE8, 0x48, 0x6B],
                [0xE8, 0x84, 0x2A],
                [0x30, 0xCA, 0x8D],
                [0x24, 0xB5, 0xC2],
            ],
            neutral: c(0x46, 0x52, 0x70),
            depth_light: -0.025,
        },
        ThemeKind::Dracula => Theme {
            kind,
            name: tr!(dracula),
            dark: true,
            bg_top: c(0x22, 0x24, 0x2F),
            bg_bottom: c(0x18, 0x19, 0x22),
            surface: c(0x2B, 0x2E, 0x3B),
            surface_hi: c(0x37, 0x3B, 0x4C),
            stroke: c(0x43, 0x47, 0x5C),
            text: c(0xF4, 0xF5, 0xEF),
            text_dim: c(0xB4, 0xB9, 0xCE),
            text_faint: c(0x98, 0x9E, 0xBA),
            accent: c(0xA9, 0x82, 0xEA),
            accent2: c(0xEB, 0x6B, 0xB8),
            danger: c(0xEC, 0x55, 0x5C),
            ok: c(0x4A, 0xD9, 0x7B),
            warn: c(0xE6, 0xCA, 0x68),
            wheel: &[
                [0x56, 0xC2, 0xE0],
                [0xA0, 0x78, 0xE8],
                [0xE2, 0x68, 0xB5],
                [0xE6, 0x57, 0x5F],
                [0xEB, 0x9A, 0x52],
                [0xD4, 0xCA, 0x54],
                [0x48, 0xCA, 0x77],
            ],
            neutral: c(0x5B, 0x67, 0x8E),
            depth_light: -0.025,
        },
        ThemeKind::Nord => Theme {
            kind,
            name: tr!(nord),
            dark: true,
            bg_top: c(0x29, 0x2E, 0x39),
            bg_bottom: c(0x20, 0x25, 0x2E),
            surface: c(0x33, 0x39, 0x47),
            surface_hi: c(0x3E, 0x46, 0x57),
            stroke: c(0x49, 0x53, 0x67),
            text: c(0xEB, 0xEE, 0xF4),
            text_dim: c(0xC5, 0xCD, 0xDA),
            text_faint: c(0xA3, 0xAC, 0xBF),
            accent: c(0x7B, 0xB4, 0xC7),
            accent2: c(0xA8, 0x84, 0xA2),
            danger: c(0xBF, 0x61, 0x6A),
            ok: c(0x8F, 0xB3, 0x7C),
            warn: c(0xDB, 0xB9, 0x75),
            wheel: &[
                [0x6A, 0xA9, 0xBC],
                [0x6C, 0x8E, 0xB5],
                [0x5E, 0x7D, 0xA8],
                [0xA2, 0x7B, 0x9C],
                [0xBC, 0x61, 0x6B],
                [0xC7, 0x81, 0x6A],
                [0xD1, 0xB1, 0x6F],
                [0x88, 0xAD, 0x76],
            ],
            neutral: c(0x4E, 0x58, 0x6C),
            depth_light: -0.02,
        },
        ThemeKind::CrispLight => Theme {
            kind,
            name: tr!(crisp_light),
            dark: false,
            bg_top: c(0xF6, 0xF7, 0xFA),
            bg_bottom: c(0xEC, 0xEF, 0xF5),
            surface: c(0xFF, 0xFF, 0xFF),
            surface_hi: c(0xF1, 0xF4, 0xF9),
            stroke: c(0xDA, 0xE0, 0xEC),
            text: c(0x16, 0x1A, 0x24),
            text_dim: c(0x52, 0x5D, 0x73),
            text_faint: c(0x66, 0x70, 0x86),
            accent: c(0x25, 0x63, 0xEB),
            accent2: c(0x7C, 0x3A, 0xED),
            danger: c(0xD9, 0x2D, 0x20),
            ok: c(0x12, 0x96, 0x45),
            warn: c(0xD9, 0x77, 0x06),
            wheel: &[
                [0x2A, 0x65, 0xE3],
                [0x76, 0x3E, 0xE3],
                [0xCC, 0x2D, 0x78],
                [0xD9, 0x34, 0x51],
                [0xE0, 0x62, 0x19],
                [0xC2, 0x8B, 0x0E],
                [0x19, 0x9B, 0x4C],
                [0x12, 0x8F, 0x84],
                [0x12, 0x81, 0xC2],
            ],
            neutral: c(0x9E, 0xA6, 0xB5),
            depth_light: 0.025,
        },
    }
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn configure_fonts(ctx: &egui::Context) {
    let mut defs = FontDefinitions::default();

    #[cfg(target_os = "macos")]
    {
        use egui::FontData;
        use egui::epaint::text::VariationCoords;
        use std::sync::Arc;

        let mut add = |file: &str, faces: &[(&str, FontFamily, VariationCoords)]| {
            let Ok(bytes) = std::fs::read(file) else {
                return;
            };
            let face = FontData::from_owned(bytes);
            for (name, family, coords) in faces {
                let mut weighted = face.clone();
                weighted.tweak.coords = coords.clone();
                defs.font_data
                    .insert((*name).to_owned(), Arc::new(weighted));
                defs.families
                    .entry(family.clone())
                    .or_default()
                    .insert(0, (*name).to_owned());
            }
        };
        add(
            "/System/Library/Fonts/SFNS.ttf",
            &[
                (
                    "sf_pro",
                    FontFamily::Proportional,
                    VariationCoords::new([(b"wght", 400.0), (b"opsz", 17.0)]),
                ),
                (
                    "sf_pro_semibold",
                    semibold(),
                    VariationCoords::new([(b"wght", 600.0), (b"opsz", 17.0)]),
                ),
            ],
        );
        add(
            "/System/Library/Fonts/SFNSMono.ttf",
            &[(
                "sf_mono",
                FontFamily::Monospace,
                VariationCoords::new([(b"wght", 400.0)]),
            )],
        );
    }
    let proportional = defs.families.entry(FontFamily::Proportional).or_default();
    proportional.push("Hack".to_owned());
    let fallbacks = proportional.clone();
    defs.families
        .entry(semibold())
        .or_default()
        .extend(fallbacks);

    ctx.set_fonts(defs);
}

pub fn apply_theme(ctx: &egui::Context, theme: &Theme) {
    let mut visuals = if theme.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = theme.surface;
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_stroke = Stroke::new(1.0_f32, theme.stroke);
    visuals.faint_bg_color = theme.bg_bottom;
    visuals.extreme_bg_color = theme.bg_bottom;
    let edge = |width: f32, color: Color32| Stroke::new(width, color);
    let widgets = &mut visuals.widgets;
    for (state, fill, border, text) in [
        (
            &mut widgets.noninteractive,
            theme.surface,
            edge(1.0, theme.stroke),
            theme.text,
        ),
        (
            &mut widgets.inactive,
            theme.surface_hi,
            edge(1.0, theme.stroke),
            theme.text,
        ),
        (
            &mut widgets.hovered,
            lerp_color(theme.surface_hi, theme.accent, 0.14),
            edge(1.0, theme.accent),
            theme.text,
        ),
        (
            &mut widgets.active,
            lerp_color(theme.surface_hi, theme.accent, 0.30),
            edge(1.2, theme.accent),
            theme.text,
        ),
        (
            &mut widgets.open,
            lerp_color(theme.surface_hi, theme.accent, 0.10),
            edge(1.0, theme.accent),
            theme.text,
        ),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = border;
        state.fg_stroke = edge(1.0, text);
        state.corner_radius = CornerRadius::same(7);
        state.expansion = 0.0;
    }
    visuals.selection.bg_fill = with_alpha(theme.accent, 0.26);
    visuals.selection.stroke = Stroke::new(1.0_f32, theme.accent);

    let mut style = Style {
        visuals,
        ..Style::default()
    };
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.text_styles = BTreeMap::from([
        (TextStyle::Heading, FontId::new(18.0, semibold())),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(11.5, FontFamily::Monospace),
        ),
    ]);
    ctx.set_theme(if theme.dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    });
    ctx.set_global_style(style);
}

pub fn to_hsl(c: Color32) -> (f32, f32, f32) {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    if (max - min).abs() < 1e-5 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if (max - r).abs() < 1e-5 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-5 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn from_hsl(h: f32, s: f32, l: f32) -> Color32 {
    let hue = |p: f32, q: f32, mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return Color32::from_rgb(v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let r = hue(p, q, h + 1.0 / 3.0);
    let g = hue(p, q, h);
    let b = hue(p, q, h - 1.0 / 3.0);
    Color32::from_rgb(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        l(a.r(), b.r()),
        l(a.g(), b.g()),
        l(a.b(), b.b()),
        l(a.a(), b.a()),
    )
}

pub fn with_alpha(col: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        col.r(),
        col.g(),
        col.b(),
        (a.clamp(0.0, 1.0) * col.a() as f32).round() as u8,
    )
}

fn luminance(color: Color32) -> f32 {
    let channel = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

pub fn contrast(one: Color32, other: Color32) -> f32 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

pub fn readable_on(fill: Color32) -> Color32 {
    if contrast(Color32::WHITE, fill) >= contrast(INK, fill) {
        Color32::WHITE
    } else {
        INK
    }
}

pub fn lighten(col: Color32, amount: f32) -> Color32 {
    let (h, s, l) = to_hsl(col);
    from_hsl(h, s, l + amount)
}

pub fn lighten_capped(col: Color32, amount: f32, max_l: f32) -> Color32 {
    let (h, s, l) = to_hsl(col);
    let target = (l + amount).clamp(0.14, max_l);
    from_hsl(h, s, target)
}

impl Theme {
    pub fn growth_color(&self) -> Color32 {
        if self.dark {
            c(232, 112, 106)
        } else {
            c(217, 83, 74)
        }
    }

    pub fn shrink_color(&self) -> Color32 {
        if self.dark {
            c(75, 151, 234)
        } else {
            c(47, 127, 216)
        }
    }

    pub fn change_color(&self, share: f32) -> Color32 {
        const BARELY_CHANGED: f32 = 0.01;
        if share.abs() < BARELY_CHANGED {
            return self.aggregate_color();
        }
        let hue = if share > 0.0 {
            self.growth_color()
        } else {
            self.shrink_color()
        };
        let strength = 0.2 + 0.6 * share.abs().min(1.0).sqrt();
        lerp_color(self.aggregate_color(), hue, strength)
    }

    pub fn wheel_at(&self, t: f32) -> Color32 {
        let n = self.wheel.len();
        let x = t.rem_euclid(1.0) * n as f32;
        let i = x.floor() as usize % n;
        let j = (i + 1) % n;
        let f = x.fract();
        let a = self.wheel[i];
        let b = self.wheel[j];
        lerp_color(c(a[0], a[1], a[2]), c(b[0], b[1], b[2]), f)
    }

    pub fn aggregate_color(&self) -> Color32 {
        let bg = lerp_color(self.bg_top, self.bg_bottom, 0.5);
        lerp_color(bg, self.neutral, 0.55)
    }

    pub fn segment_color(&self, mid: f32, depth: usize, is_leaf: bool) -> Color32 {
        let base = self.wheel_at(mid);
        let (h, s, l) = to_hsl(base);
        let d = depth.saturating_sub(1) as f32;
        let mut l2 = l + d * self.depth_light;
        let mut s2 = s * (1.0 - d * 0.03);
        if is_leaf {
            l2 += 0.02 * self.depth_light.signum();
            s2 *= 0.88;
        }
        let (min_l, max_l) = if self.dark {
            (0.26, 0.62)
        } else {
            (0.32, 0.66)
        };
        from_hsl(h, s2.clamp(0.25, 0.92), l2.clamp(min_l, max_l))
    }

    pub fn key_color(&self, key: &str, depth: usize) -> Color32 {
        if key.starts_with("Unmarked") {
            return self.aggregate_color();
        }
        let mut hash: u32 = 2_166_136_261;
        for b in key.as_bytes() {
            hash ^= *b as u32;
            hash = hash.wrapping_mul(16_777_619);
        }
        let t = (hash % 1000) as f32 / 1000.0;
        self.segment_color(t, depth + 1, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_colour_is_readable_on_its_surface() {
        for kind in ThemeKind::ALL {
            let theme = theme_for(kind);
            for text in [theme.text, theme.text_dim, theme.text_faint] {
                let contrast = contrast(text, theme.surface);
                assert!(contrast >= 4.5, "{}: {text:?} {contrast:.2}", theme.name);
            }
        }
    }

    #[test]
    fn test_wheel_and_hsl_roundtrip() {
        let theme = theme_for(ThemeKind::Obsidian);
        let c0 = theme.wheel_at(0.0);
        let c1 = theme.wheel_at(1.0);
        assert_eq!(c0, c1);
        let seg = theme.segment_color(0.35, 2, false);
        assert!(seg.a() == 255);
    }
}
