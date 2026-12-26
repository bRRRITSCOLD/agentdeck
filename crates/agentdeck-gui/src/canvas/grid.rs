//! The dots of the plane (spec §15): the canvas's, and what shows between the terminals in Focus.

use brrritscold_core_gpui::ActiveTheme as _;
use gpui::{App, Bounds, IntoElement, Pixels, Styled as _, Window, canvas, fill, point, px, size};

use super::camera::Camera;

/// How wide a dot is. Raw in Penpot too, as its 24px step is.
const DOT: f32 = 2.;

/// Draws the dots of the plane at `bounds`, looked at from `camera`.
pub fn paint(bounds: Bounds<Pixels>, camera: Camera, window: &mut Window, cx: &App) {
    let color = cx.theme().semantic().border;
    let (first, step) = camera.grid();
    let dots = |from: f64, length: Pixels| {
        let count = ((f64::from(length) - from) / step).ceil().max(0.) as usize;
        // On whole pixels, so every dot is as sharp as the next.
        (0..count).map(move |at| px((from + at as f64 * step).round() as f32))
    };
    for y in dots(first.y, bounds.size.height) {
        for x in dots(first.x, bounds.size.width) {
            let dot = Bounds::new(
                bounds.origin + point(x - px(DOT / 2.), y - px(DOT / 2.)),
                size(px(DOT), px(DOT)),
            );
            window.paint_quad(fill(dot, color));
        }
    }
}

/// The plane at rest, filling what it is in.
pub fn dots() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, (), window, cx| paint(bounds, Camera::default(), window, cx),
    )
    .absolute()
    .inset_0()
}
