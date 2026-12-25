/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! The configured palette applied to each widget. `fade` runs from 0 to 1 as a screen comes in.

use iced::widget::{button, container, scrollable};
use iced::{Background, Border, Color, Shadow, Theme, Vector, theme};

use crate::config::{Palette, Style};

#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub background: Color,
    pub foreground: Color,
    pub muted: Color,
    pub border: Color,
    pub surface: Color,
    pub accent: Color,
    pub accent_foreground: Color,
    pub success: Color,
    pub danger: Color,
    pub radius: f32,
    pub border_width: f32,
}

impl Look {
    pub fn new(style: &Style, dark: bool) -> Self {
        let p: &Palette = if dark { &style.dark } else { &style.light };
        Self {
            background: p.background.color(),
            foreground: p.foreground.color(),
            muted: p.muted.color(),
            border: p.border.color(),
            surface: p.surface.color(),
            accent: p.accent.color(),
            accent_foreground: p.accent_foreground.color(),
            success: p.success.color(),
            danger: p.danger.color(),
            radius: style.radius,
            border_width: style.border_width,
        }
    }

    pub fn theme(&self) -> Theme {
        Theme::custom(
            "nixos-updater",
            theme::Palette {
                background: opaque(self.background),
                text: self.foreground,
                primary: self.accent,
                success: self.success,
                warning: self.accent,
                danger: self.danger,
            },
        )
    }

    pub fn window(self, decorated: bool) -> impl Fn(&Theme) -> container::Style {
        move |_| container::Style {
            text_color: Some(self.foreground),
            background: Some(Background::Color(self.background)),
            border: if decorated {
                Border::default()
            } else {
                Border {
                    radius: self.radius.into(),
                    width: self.border_width,
                    color: self.border,
                }
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }

    pub fn primary(self, fade: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
        move |_, status| {
            let base = match status {
                button::Status::Hovered => lighten(self.accent, 0.08),
                button::Status::Pressed => darken(self.accent, 0.08),
                button::Status::Disabled => with_alpha(self.accent, 0.5),
                button::Status::Active => self.accent,
            };
            let lifted = matches!(status, button::Status::Hovered);
            button::Style {
                background: Some(Background::Color(scale_alpha(base, fade))),
                text_color: scale_alpha(self.accent_foreground, fade),
                border: Border {
                    radius: (self.radius * 0.55).into(),
                    width: 0.0,
                    color: Color::TRANSPARENT,
                },
                shadow: Shadow {
                    color: scale_alpha(with_alpha(self.accent, 0.35), fade),
                    offset: Vector::new(0.0, if lifted { 3.0 } else { 1.5 }),
                    blur_radius: if lifted { 12.0 } else { 6.0 },
                },
                snap: true,
            }
        }
    }

    pub fn secondary(self, fade: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
        move |_, status| {
            let background = match status {
                button::Status::Hovered => with_alpha(self.foreground, self.surface.a + 0.06),
                button::Status::Pressed => with_alpha(self.foreground, self.surface.a + 0.12),
                _ => self.surface,
            };
            button::Style {
                background: Some(Background::Color(scale_alpha(background, fade))),
                text_color: scale_alpha(self.foreground, fade),
                border: Border {
                    radius: (self.radius * 0.55).into(),
                    width: 0.0,
                    color: Color::TRANSPARENT,
                },
                shadow: Shadow::default(),
                snap: true,
            }
        }
    }

    pub fn chip(self, fade: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
        move |_, status| {
            let (background, border) = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    (with_alpha(self.accent, 0.14), self.accent)
                }
                _ => (Color::TRANSPARENT, self.border),
            };
            button::Style {
                background: Some(Background::Color(scale_alpha(background, fade))),
                text_color: scale_alpha(self.foreground, fade),
                border: Border {
                    radius: 999.0.into(),
                    width: 1.0,
                    color: scale_alpha(border, fade),
                },
                shadow: Shadow::default(),
                snap: true,
            }
        }
    }

    pub fn close(self) -> impl Fn(&Theme, button::Status) -> button::Style {
        move |_, status| button::Style {
            background: match status {
                button::Status::Hovered | button::Status::Pressed => {
                    Some(Background::Color(with_alpha(self.danger, 0.16)))
                }
                _ => None,
            },
            text_color: match status {
                button::Status::Hovered | button::Status::Pressed => self.danger,
                _ => self.muted,
            },
            border: Border {
                radius: 999.0.into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }

    pub fn log(self) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
        move |theme, status| {
            let mut style = scrollable::default(theme, status);
            style.container = container::Style {
                background: Some(Background::Color(self.surface)),
                border: Border {
                    radius: (self.radius * 0.45).into(),
                    ..Border::default()
                },
                ..container::Style::default()
            };
            style.vertical_rail.scroller.background =
                Background::Color(with_alpha(self.muted, 0.5));
            style.vertical_rail.background = None;
            style
        }
    }
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    Color {
        a: a.clamp(0.0, 1.0),
        ..c
    }
}

pub fn scale_alpha(c: Color, fade: f32) -> Color {
    Color {
        a: c.a * fade.clamp(0.0, 1.0),
        ..c
    }
}

fn opaque(c: Color) -> Color {
    with_alpha(c, 1.0)
}

fn lighten(c: Color, by: f32) -> Color {
    Color {
        r: (c.r + by).min(1.0),
        g: (c.g + by).min(1.0),
        b: (c.b + by).min(1.0),
        a: c.a,
    }
}

fn darken(c: Color, by: f32) -> Color {
    Color {
        r: (c.r - by).max(0.0),
        g: (c.g - by).max(0.0),
        b: (c.b - by).max(0.0),
        a: c.a,
    }
}
