//! One continuous silhouette avoids double alpha where the two lobes meet.
use crate::ui::{
    Tokens,
    design::{
        glass::{NAV_RADIUS, TAB_RADIUS},
        space,
    },
    mix_rgb,
};
use gpui_kit::{
    Background, Bounds, PathBuilder, Pixels, Window, fill, linear_color_stop, linear_gradient,
    point, px, rgba, size,
};

/// Coordinates run along the rail/strip, then across it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub start: f32,
    pub end: f32,
    pub waist: f32,
}

impl Shape {
    pub fn at(bounds: Bounds<Pixels>, vertical: bool) -> Self {
        let (start, end) = if vertical {
            (bounds.top(), bounds.bottom())
        } else {
            (bounds.left(), bounds.right())
        };
        Self {
            start: start.into(),
            end: end.into(),
            waist: 0.,
        }
    }

    // A translucent wash plus two opposing highlights; avoid an opaque contour
    // around the silhouette, particularly over the expanded sidebar.
    pub fn paint(self, window: &mut Window, t: Tokens, bounds: Bounds<Pixels>, vertical: bool) {
        let radius = if vertical { NAV_RADIUS } else { TAB_RADIUS };
        let light = super::Glass::highlight(t);
        let dark = crate::ui::luminance(t.ink) > 0.5;
        let shoulder = if dark {
            mix_rgb(t.background, t.accent, 34)
        } else {
            mix_rgb(light, t.accent, 12)
        };
        let tint = linear_gradient(
            147.,
            linear_color_stop(rgba((shoulder << 8) | 164), 0.),
            linear_color_stop(rgba((mix_rgb(t.accent_soft, t.accent, 30) << 8) | 117), 1.),
        );
        let (offset, width) = if vertical {
            (bounds.left(), bounds.size.width)
        } else {
            (bounds.top(), bounds.size.height)
        };
        let inset = space::HAIRLINE * 0.5;
        let a = self.start + inset;
        let b = self.end - inset;
        let h = f32::from(width) - space::HAIRLINE;
        if b <= a || h <= 0. {
            return;
        }
        let r = (f32::from(radius) - inset)
            .min((b - a) * 0.5 * (1. - self.waist * 2.))
            .min(h * 0.5);
        let mid = (a + b) * 0.5;
        let bridge = self.waist * h;
        let p = |along: f32, cross: f32| {
            let cross = offset + px(cross + inset);
            if vertical {
                point(cross, px(along))
            } else {
                point(px(along), cross)
            }
        };
        // The two horizontal tangents meet at the neck without a hard seam.
        let edge = |path: &mut PathBuilder, from: f32, to: f32, y: f32, pinch: f32| {
            let d = (to - from) * 0.15;
            path.cubic_bezier_to(
                p(mid, y + pinch),
                p(from + 2. * d, y),
                p(mid - d, y + pinch),
            );
            path.cubic_bezier_to(p(to, y), p(mid + d, y + pinch), p(to - 2. * d, y));
        };
        let mut body = PathBuilder::fill();
        body.move_to(p(a + r, 0.));
        edge(&mut body, a + r, b - r, 0., bridge);
        body.curve_to(p(b, r), p(b, 0.));
        body.line_to(p(b, h - r));
        body.curve_to(p(b - r, h), p(b, h));
        edge(&mut body, b - r, a + r, h, -bridge);
        body.curve_to(p(a, h - r), p(a, h));
        body.line_to(p(a, r));
        body.curve_to(p(a + r, 0.), p(a, 0.));
        body.close();
        if let Ok(path) = body.build() {
            window.paint_path(path, tint);
        }
        // Local arcs only on the two opposing bevels. Follow the moving
        // shoulders rather than outlining the entire control.
        for (start, sign, alpha) in [(a, 1., 154), (b, -1., 77)] {
            let q = |u: f32, v: f32| p(start + u * sign, if sign > 0. { v } else { h - v });
            let mut gleam = PathBuilder::stroke(px(space::HAIRLINE));
            gleam.move_to(q(r, inset));
            gleam.curve_to(q(inset, r), q(inset, inset));
            if let Ok(path) = gleam.build() {
                window.paint_path(path, rgba((light << 8) | alpha));
            }
        }
        // The soft inner reflection stays inside the neck, including on
        // a compact icon. The same center follows both axes during reversal.
        let depth = h * (1. - 2. * self.waist);
        let (w, height) = if vertical {
            (depth, b - a)
        } else {
            (b - a, depth)
        };
        let caustic = Bounds::centered_at(p(mid, h * 0.5), size(px(w * 0.84), px(height * 0.71)));
        window.paint_quad(fill(caustic, reflection(t)).corner_radii(radius));
    }
}

pub(crate) fn reflection(t: Tokens) -> Background {
    let light = super::Glass::highlight(t);
    let peak = if crate::ui::luminance(t.ink) > 0.5 {
        24
    } else {
        54
    };
    linear_gradient(
        161.,
        linear_color_stop(rgba((light << 8) | peak), 0.),
        linear_color_stop(rgba(light << 8), 1.),
    )
}
