/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! The animated pieces: the emblem beside the title and the progress bar.

use std::f32::consts::{PI, TAU};

use iced::mouse::Cursor;
use iced::widget::canvas::path::Arc;
use iced::widget::canvas::{self, Fill, Frame, Geometry, Path, Stroke, gradient};
use iced::{Color, Point, Radians, Rectangle, Renderer, Size, Theme};

use super::style::{Look, scale_alpha, with_alpha};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Clock,
    Check,
    Spinner,
    Download,
    Updating,
    Restart,
    Warning,
}

/// `entry` runs from 0 to 1 as the screen comes in; `time` is in seconds and drives the loops.
pub struct Emblem {
    pub glyph: Glyph,
    pub look: Look,
    pub entry: f32,
    pub time: f32,
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c = 1.70158;
    1.0 + (c + 1.0) * (t - 1.0).powi(3) + c * (t - 1.0).powi(2)
}

fn round(width: f32, color: Color) -> Stroke<'static> {
    Stroke::default()
        .with_width(width)
        .with_color(color)
        .with_line_cap(canvas::LineCap::Round)
        .with_line_join(canvas::LineJoin::Round)
}

/// The first `t` of the polyline through `points`.
fn partial(points: &[Point], t: f32) -> Path {
    let lengths: Vec<f32> = points.windows(2).map(|w| w[0].distance(w[1])).collect();
    let total: f32 = lengths.iter().sum();
    let mut left = total * t.clamp(0.0, 1.0);
    Path::new(|b| {
        b.move_to(points[0]);
        for (i, len) in lengths.iter().enumerate() {
            let (a, z) = (points[i], points[i + 1]);
            if left >= *len {
                b.line_to(z);
                left -= len;
            } else {
                let f = if *len > 0.0 { left / len } else { 0.0 };
                b.line_to(Point::new(a.x + (z.x - a.x) * f, a.y + (z.y - a.y) * f));
                break;
            }
        }
    })
}

fn arc(center: Point, radius: f32, start: f32, end: f32) -> Path {
    Path::new(|b| {
        b.arc(Arc {
            center,
            radius,
            start_angle: Radians(start),
            end_angle: Radians(end),
        });
    })
}

impl<Message> canvas::Program<Message> for Emblem {
    type State = ();

    fn draw(
        &self,
        (): &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let size = bounds.width.min(bounds.height);
        let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let fade = ease_out(self.entry);
        let grow = 0.82 + 0.18 * ease_out_back(self.entry);
        let r = size * 0.42 * grow;
        let line = (size * 0.065).max(2.0);
        let color = match self.glyph {
            Glyph::Check => self.look.success,
            Glyph::Warning => self.look.danger,
            _ => self.look.accent,
        };
        let tint = scale_alpha(with_alpha(color, 0.16), fade);
        let ink = scale_alpha(color, fade);

        if self.glyph == Glyph::Download {
            let phase = (self.time / 2.4).fract();
            let ring = r * (1.0 + phase * 0.35);
            let alpha = 0.35 * (1.0 - phase) * fade;
            frame.stroke(
                &Path::circle(c, ring),
                round(line * 0.6, with_alpha(color, alpha)),
            );
        }
        frame.fill(&Path::circle(c, r), tint);

        let u = r / 10.0;
        let at = |x: f32, y: f32| Point::new(c.x + x * u, c.y + y * u);
        match self.glyph {
            Glyph::Check => {
                let draw = ((self.entry - 0.25) / 0.75).clamp(0.0, 1.0);
                let points = [at(-4.2, 0.4), at(-1.2, 3.3), at(4.6, -3.4)];
                frame.stroke(&partial(&points, ease_out(draw)), round(line * 1.1, ink));
            }
            Glyph::Clock => {
                frame.stroke(&Path::circle(c, r * 0.56), round(line, ink));
                let minute = -PI / 2.0 + ease_out(self.entry) * TAU;
                let hand = |angle: f32, length: f32| {
                    [
                        c,
                        Point::new(c.x + length * angle.cos(), c.y + length * angle.sin()),
                    ]
                };
                frame.stroke(&partial(&hand(minute, r * 0.40), 1.0), round(line, ink));
                frame.stroke(&partial(&hand(0.0, r * 0.28), 1.0), round(line, ink));
            }
            Glyph::Spinner | Glyph::Updating => {
                frame.stroke(
                    &Path::circle(c, r * 0.78),
                    round(line, scale_alpha(with_alpha(color, 0.18), fade)),
                );
                let start = self.time * TAU * 0.85;
                let sweep = PI * (0.55 + 0.35 * (self.time * 1.7).sin().abs());
                frame.stroke(&arc(c, r * 0.78, start, start + sweep), round(line, ink));
                if self.glyph == Glyph::Updating {
                    let bob = (self.time * 3.0).sin() * 0.6;
                    let shaft = [at(0.0, -3.2 + bob), at(0.0, 2.6 + bob)];
                    let head = [at(-2.4, 0.4 + bob), at(0.0, 2.8 + bob), at(2.4, 0.4 + bob)];
                    frame.stroke(&partial(&shaft, 1.0), round(line, ink));
                    frame.stroke(&partial(&head, 1.0), round(line, ink));
                }
            }
            Glyph::Download => {
                let bob = (self.time * 2.2).sin() * 0.7;
                let shaft = [at(0.0, -4.4 + bob), at(0.0, 3.0 + bob)];
                let head = [at(-3.2, 0.0 + bob), at(0.0, 3.2 + bob), at(3.2, 0.0 + bob)];
                frame.stroke(&partial(&shaft, 1.0), round(line * 1.1, ink));
                frame.stroke(&partial(&head, 1.0), round(line * 1.1, ink));
            }
            Glyph::Restart => {
                let turn = (1.0 - ease_out(self.entry)) * -PI * 0.6;
                let start = -PI * 0.35 + turn;
                let end = start + PI * 1.6;
                frame.stroke(&arc(c, r * 0.52, start, end), round(line * 1.1, ink));
                let tip = Point::new(c.x + r * 0.52 * end.cos(), c.y + r * 0.52 * end.sin());
                let along = end + PI / 2.0;
                let back = |angle: f32| {
                    Point::new(
                        tip.x + 2.6 * u * (along + angle).cos(),
                        tip.y + 2.6 * u * (along + angle).sin(),
                    )
                };
                let head = [back(PI - 0.75), tip, back(PI + 0.75)];
                frame.stroke(&partial(&head, 1.0), round(line * 1.1, ink));
            }
            Glyph::Warning => {
                let shake = (1.0 - self.entry).clamp(0.0, 1.0) * (self.entry * 28.0).sin() * 1.2;
                let stem = [at(shake, -4.2), at(shake, 1.2)];
                frame.stroke(&partial(&stem, 1.0), round(line * 1.2, ink));
                frame.fill(&Path::circle(at(shake, 4.0), line * 0.75), ink);
            }
        }
        vec![frame.into_geometry()]
    }
}

/// `fraction` is how far along the update is, or `None` while nobody knows.
pub struct Bar {
    pub fraction: Option<f32>,
    pub look: Look,
    pub time: f32,
    pub fade: f32,
}

impl<Message> canvas::Program<Message> for Bar {
    type State = ();

    fn draw(
        &self,
        (): &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let radius = h / 2.0;
        frame.fill(
            &Path::rounded_rectangle(Point::ORIGIN, Size::new(w, h), radius.into()),
            scale_alpha(with_alpha(self.look.foreground, 0.10), self.fade),
        );

        let accent = scale_alpha(self.look.accent, self.fade);
        let glow = scale_alpha(Color::WHITE, 0.35 * self.fade);
        let (x, width) = if let Some(f) = self.fraction {
            (0.0, (w * f.clamp(0.0, 1.0)).max(h))
        } else {
            let span = w * 0.32;
            let travel = (self.time * 0.75).fract();
            let x = -span + (w + span) * ease_in_out(travel);
            (x.max(0.0), (x + span).min(w) - x.max(0.0))
        };
        if width <= 0.0 {
            return vec![frame.into_geometry()];
        }
        let filled =
            Path::rounded_rectangle(Point::new(x, 0.0), Size::new(width, h), radius.into());
        frame.fill(&filled, accent);

        let sweep = (self.time * 0.6).fract();
        let band = w * 0.25;
        let center = -band + (w + band * 2.0) * sweep;
        let shine = gradient::Linear::new(
            Point::new(center - band, 0.0),
            Point::new(center + band, 0.0),
        )
        .add_stop(0.0, Color::TRANSPARENT)
        .add_stop(0.5, glow)
        .add_stop(1.0, Color::TRANSPARENT);
        frame.fill(&filled, Fill::from(shine));
        vec![frame.into_geometry()]
    }
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}
