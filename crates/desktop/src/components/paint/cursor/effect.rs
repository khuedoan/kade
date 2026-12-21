use super::motion::{Echo, MAX_DEPARTURES, Playback, View};
use super::{Cursor, PaneCursor, quad};
use crate::components::{Metrics, Screen};
use crate::theme::{CursorStyle, readable_accent};
use gpui::{
    App, Bounds, BoxShadow, ContentMask, Corners, Hsla, PathBuilder, Pixels, Point, Rgba, Size,
    Window, fill, hsla, linear_color_stop, linear_gradient, point, px, rgb, size,
};
use kade_config::theme::{CursorEffect, CursorEffectMotion};

pub(crate) struct CursorDecoration {
    cursor: Cursor,
    effect: CursorEffect,
    echoes: [Option<Echo>; MAX_DEPARTURES],
    view: View,
}

impl CursorDecoration {
    pub(crate) fn prepare(
        cursor: Cursor,
        effect: CursorEffect,
        motion: CursorEffectMotion,
        bounds: Bounds<Pixels>,
        cell_size: Size<Pixels>,
        now_ms: u64,
        window: &mut Window,
    ) -> Option<Self> {
        if !window.is_visible()
            || bounds.is_empty()
            || !bounds.intersects(&cursor.bounds)
            || !window.content_mask().bounds.intersects(&cursor.bounds)
        {
            return None;
        }

        let view = View {
            bounds,
            cell_size,
            scale: window.scale_factor(),
            shape: cursor.style,
            effect,
        };
        let echoes = match (effect, motion) {
            (CursorEffect::Off | CursorEffect::Glow | CursorEffect::Gradient, _)
            | (_, CursorEffectMotion::Static) => [None; MAX_DEPARTURES],
            (_, CursorEffectMotion::Animated) => {
                window.with_global_id("terminal-cursor-effect".into(), |id, window| {
                    window.with_element_state(id, |previous, window| {
                        let playback = Playback::sample(previous, view, cursor.bounds, now_ms);
                        let echoes = playback.echoes(now_ms);
                        if echoes[0].is_some() {
                            window.request_animation_frame();
                        }
                        (echoes, playback)
                    })
                })
            }
        };
        Some(Self {
            cursor,
            effect,
            echoes,
            view,
        })
    }

    pub(crate) fn paint(
        mut self,
        screen: &Screen,
        metrics: &Metrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(
            Some(ContentMask {
                bounds: self.view.bounds,
            }),
            |window| {
                self.paint_effect(window);
                self.cursor.paint(screen, metrics, window, cx);
            },
        );
    }

    fn paint_effect(&mut self, window: &mut Window) {
        let color = rgb(self.cursor.color);
        let tip = stroke_bounds(self.cursor.bounds, self.view.shape, self.view.scale);
        let latest = self.echoes[0];

        match self.effect {
            CursorEffect::Off => {}
            CursorEffect::Trail => {
                for echo in self.echoes.iter().rev().flatten() {
                    window.paint_quad(quad(
                        echo.bounds,
                        self.view.shape,
                        color.opacity(echo.remaining.powi(2) * 0.32).into(),
                        self.view.scale,
                    ));
                }
            }
            CursorEffect::Sweep => {
                if let Some(echo) = latest {
                    let from = stroke_bounds(echo.bounds, self.view.shape, self.view.scale);
                    ribbon(
                        from.center(),
                        tip.center(),
                        tip.size.height,
                        echo.remaining,
                        color,
                        window,
                    );
                }
            }
            CursorEffect::Comet => {
                if let Some(echo) = latest {
                    let from = stroke_bounds(echo.bounds, self.view.shape, self.view.scale);
                    comet(from.center(), tip.center(), echo.remaining, color, window);
                }
            }
            CursorEffect::Glow => glow(tip, color.opacity(0.46).into(), 4., window),
            CursorEffect::Blaze => {
                let heat = latest.map_or(0., |echo| echo.remaining.powi(2));
                let amber = color.blend(rgb(0xff_a3_51).opacity(0.65));
                glow(
                    tip,
                    amber.opacity(0.30_f32.mul_add(heat, 0.36)).into(),
                    2.0_f32.mul_add(heat, 3.),
                    window,
                );
            }
            CursorEffect::Gradient => {
                let violet = color.blend(rgb(0x80_70_ff).opacity(0.8));
                let gradient = linear_gradient(
                    150.,
                    linear_color_stop(violet.opacity(0.56), 0.),
                    linear_color_stop(color.opacity(0.22), 1.),
                );
                window.paint_quad(fill(tip.dilate(px(2.)), gradient).corner_radii(px(2.)));
            }
            CursorEffect::Rainbow => {
                let origin = self.cursor.bounds.origin;
                let position = latest.map_or(origin, |echo| {
                    origin + (echo.bounds.origin - origin) * echo.remaining.powi(2)
                });
                let offset = position - self.view.bounds.origin;
                let column = offset.x / self.view.cell_size.width;
                let row = offset.y / self.view.cell_size.height;
                let hue = column.mul_add(0.071, row * 0.13).rem_euclid(1.);
                let tint = Rgba::from(hsla(hue, 0.68, 0.58, 1.));
                self.cursor.color = readable_accent(u32::from(tint) >> 8, self.cursor.ink);
            }
        }
    }
}

fn stroke_bounds(cell: Bounds<Pixels>, shape: PaneCursor, scale: f32) -> Bounds<Pixels> {
    let stroke = px(1. / scale);
    match shape {
        PaneCursor::Active(CursorStyle::Bar) => Bounds::new(
            cell.origin,
            size(stroke.min(cell.size.width), cell.size.height),
        ),
        PaneCursor::Active(CursorStyle::Underline) => {
            let height = (stroke * 2.).min(cell.size.height);
            Bounds::new(
                point(cell.left(), cell.bottom() - height),
                size(cell.size.width, height),
            )
        }
        PaneCursor::Active(CursorStyle::Block) | PaneCursor::Outline => cell,
    }
}

fn glow(bounds: Bounds<Pixels>, color: Hsla, radius: f32, window: &mut Window) {
    let shadow = BoxShadow::new(px(0.), px(0.), color)
        .blur_radius(px(radius))
        .spread_radius(px(1.));
    window.paint_drop_shadows(bounds, Corners::default(), &[shadow]);
}

fn ribbon(
    from: Point<Pixels>,
    tip: Point<Pixels>,
    height: Pixels,
    remaining: f32,
    color: Rgba,
    window: &mut Window,
) {
    let delta = tip - from;
    let length = f32::from(delta.x).hypot(f32::from(delta.y));
    if length < f32::EPSILON {
        return;
    }

    let tail = tip - delta * remaining;
    let half_width = f32::from(height * 0.25).clamp(1., 3.);
    let normal = point(-delta.y, delta.x) * (half_width / length);
    let mut path = PathBuilder::fill();
    path.move_to(tail);
    path.line_to(tip + normal);
    path.line_to(tip - normal);
    path.close();

    if let Ok(path) = path.build() {
        window.paint_path(path, color.opacity(remaining * 0.37));
    }
}

fn comet(
    from: Point<Pixels>,
    tip: Point<Pixels>,
    remaining: f32,
    color: Rgba,
    window: &mut Window,
) {
    for distance in [1.0_f32, 0.64, 0.37, 0.17] {
        let at = tip + (from - tip) * (distance * remaining);
        let strength = distance.mul_add(-0.65, 1.) * remaining;
        let radius = px(strength.mul_add(1.6, 1.));
        let dot = Bounds::new(at - point(radius, radius), size(radius * 2., radius * 2.));
        window.paint_quad(fill(dot, color.opacity(strength * 0.56)).corner_radii(radius));
    }
}
