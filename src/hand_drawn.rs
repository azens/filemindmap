//! Stable, screen-space pen marks. These only add ink: layout, hit areas and
//! opaque card surfaces remain the caller's responsibility.
use eframe::egui::{self, Painter, Pos2, Rect, Stroke, pos2, vec2};

fn noise(seed: u64, index: u64) -> f32 {
    let mut bits = seed.wrapping_add(index.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    bits ^= bits >> 31;
    ((bits >> 40) as f32 / 16_777_215.0) * 2.0 - 1.0
}

fn amplitude(scale: f32) -> f32 {
    scale.clamp(0.5, 1.5)
}

/// A rounded, lightly retraced outline, clipped by the caller's painter.
/// The seed is an object identity, never a frame number or screen position.
pub(crate) fn outline(painter: &Painter, rect: Rect, stroke: Stroke, seed: u64, scale: f32) {
    if !rect.is_positive()
        || stroke.width <= 0.0
        || !painter.clip_rect().intersects(rect.expand(2.0))
    {
        return;
    }
    let jitter = amplitude(scale);
    let radius = (6.0 * scale)
        .clamp(2.0, 9.0)
        .min(rect.width().min(rect.height()) * 0.25);
    let centers = [
        pos2(rect.right() - radius, rect.top() + radius),
        pos2(rect.right() - radius, rect.bottom() - radius),
        pos2(rect.left() + radius, rect.bottom() - radius),
        pos2(rect.left() + radius, rect.top() + radius),
    ];
    // A fixed count keeps every bend stable while panning or zooming. Straight
    // edges get their own intermediate samples rather than perfectly ruled lines.
    for pass in 0..2_u64 {
        let mut points = Vec::with_capacity(48);
        for corner in 0..4 {
            let start = -std::f32::consts::FRAC_PI_2 + corner as f32 * std::f32::consts::FRAC_PI_2;
            for sample in 0..6 {
                let angle = start + sample as f32 / 5.0 * std::f32::consts::FRAC_PI_2;
                let normal = vec2(angle.cos(), angle.sin());
                let index = corner as u64 * 12 + sample;
                let offset = noise(seed ^ (pass * 0x517c_c1b7), index) * jitter * 0.7;
                points.push(centers[corner] + normal * (radius + offset));
            }
            let end_angle = start + std::f32::consts::FRAC_PI_2;
            let normal = vec2(end_angle.cos(), end_angle.sin());
            let a = centers[corner] + normal * radius;
            let b = centers[(corner + 1) % 4] + normal * radius;
            for sample in 1..=6 {
                let t = sample as f32 / 7.0;
                let offset = noise(seed ^ (pass * 0x517c_c1b7), corner as u64 * 12 + 5 + sample)
                    * jitter
                    * if pass == 0 { 0.8 } else { 1.0 };
                points.push(a.lerp(b, t) + normal * offset);
            }
        }
        let ink = if pass == 0 {
            stroke
        } else {
            Stroke::new(stroke.width * 0.65, stroke.color.gamma_multiply(0.38))
        };
        painter.add(egui::Shape::closed_line(points, ink));
    }
}

/// A cubic connector with exact attachment points and a subtle second pen pass.
/// Jitter is independent of translation and bounded in logical screen points.
pub(crate) fn connector(
    painter: &Painter,
    a: Pos2,
    b: Pos2,
    control: f32,
    stroke: Stroke,
    seed: u64,
    scale: f32,
) {
    if stroke.width <= 0.0 {
        return;
    }
    let c1 = a + vec2(control, 0.0);
    let c2 = b - vec2(control, 0.0);
    let curve_bounds = Rect::from_min_max(a.min(b).min(c1).min(c2), a.max(b).max(c1).max(c2));
    if !painter.clip_rect().intersects(curve_bounds.expand(2.0)) {
        return;
    }
    let jitter = amplitude(scale);
    for pass in 0..2_u64 {
        let mut points = Vec::with_capacity(33);
        for sample in 0..=32 {
            let t = sample as f32 / 32.0;
            let u = 1.0 - t;
            let base = a.to_vec2() * (u * u * u)
                + c1.to_vec2() * (3.0 * u * u * t)
                + c2.to_vec2() * (3.0 * u * t * t)
                + b.to_vec2() * (t * t * t);
            // Smooth low-frequency variation, tapered to zero at both ends.
            let phase = t * 5.0;
            let segment = phase.floor() as u64;
            let blend = phase.fract();
            let blend = blend * blend * (3.0 - 2.0 * blend);
            let key = seed ^ (pass * 0x517c_c1b7);
            let wobble = noise(key, segment) * (1.0 - blend) + noise(key, segment + 1) * blend;
            let offset = wobble * jitter * (std::f32::consts::PI * t).sin();
            points.push(base.to_pos2() + vec2(0.0, offset));
        }
        let ink = if pass == 0 {
            stroke
        } else {
            Stroke::new(stroke.width * 0.65, stroke.color.gamma_multiply(0.38))
        };
        painter.add(egui::Shape::line(points, ink));
    }
}
