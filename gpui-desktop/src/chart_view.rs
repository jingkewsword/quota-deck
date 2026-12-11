//! GPUI drawing for chart data computed by the model layer.
use crate::chart_parity::BalanceForecast;
use crate::{history_model::BreakKind, model::PlotBreak};
use gpui_kit::*;
use std::rc::Rc;

pub fn balance_plot(
    series: Rc<Vec<Vec<(f32, f32)>>>,
    breaks: Vec<PlotBreak>,
    forecast: Option<BalanceForecast>,
    tone: Rgba,
    axis: Rgba,
    guide: Rgba,
    height: Pixels,
    projected: Vec<(f32, f32)>,
) -> impl IntoElement {
    let area = tone.alpha(0.17);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let point_for = |(x, y): (f32, f32)| point(
                bounds.origin.x + bounds.size.width * x,
                bounds.origin.y + bounds.size.height * (0.94 - 0.88 * y),
            );
            let mut zero = PathBuilder::stroke(px(1.));
            for fraction in [0.0_f32, 0.5, 1.0] {
                let y = bounds.top() + bounds.size.height * fraction;
                let mut grid = PathBuilder::stroke(px(1.));
                grid.move_to(point(bounds.left(), y));
                grid.line_to(point(bounds.right(), y));
                if let Ok(path) = grid.build() { window.paint_path(path, axis.alpha(0.45)); }
            }
            zero.move_to(point_for((0., 0.)));
            zero.line_to(point_for((1., 0.)));
            if let Ok(path) = zero.build() { window.paint_path(path, axis); }
            for break_ in &breaks {
                let from = point_for(break_.from);
                let to = point_for(break_.to);
                match break_.kind {
                    BreakKind::Gap => {
                        let mut fill = PathBuilder::fill();
                        fill.move_to(from); fill.line_to(to);
                        fill.line_to(point(to.x, point_for((0., 0.)).y));
                        fill.line_to(point(from.x, point_for((0., 0.)).y));
                        fill.close();
                        if let Ok(path) = fill.build() { window.paint_path(path, axis.alpha(0.09)); }
                        let mut line = PathBuilder::stroke(px(1.6));
                        line.move_to(from); line.line_to(to);
                        if let Ok(path) = line.build() { window.paint_path(path, axis); }
                    }
                    BreakKind::Reset => {
                        let mut line = PathBuilder::stroke(px(1.6));
                        line.move_to(point(to.x, from.y)); line.line_to(to);
                        if let Ok(path) = line.build() { window.paint_path(path, tone); }
                        let r = px(3.);
                        let mut marker = PathBuilder::fill();
                        marker.move_to(point(to.x, to.y - r));
                        marker.line_to(point(to.x + r, to.y));
                        marker.line_to(point(to.x, to.y + r));
                        marker.line_to(point(to.x - r, to.y));
                        marker.close();
                        if let Ok(path) = marker.build() { window.paint_path(path, tone); }
                    }
                }
            }
            for run in series.iter() {
                if run.len() > 1 {
                    let first = run[0];
                    let last = run[run.len() - 1];
                    let mut area_path = PathBuilder::fill();
                    area_path.move_to(point_for((first.0, 0.)));
                    for &point in run { area_path.line_to(point_for(point)); }
                    area_path.line_to(point_for((last.0, 0.)));
                    area_path.close();
                    if let Ok(path) = area_path.build() { window.paint_path(path, area); }
                }
                let mut points = run.iter().copied().map(point_for);
                let Some(first) = points.next() else { continue };
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(first);
                if run.len() == 1 { path.line_to(point(first.x + px(0.5), first.y)); }
                else { for p in points { path.line_to(p); } }
                if let Ok(path) = path.build() { window.paint_path(path, tone); }
            }
            if !projected.is_empty() {
                let mut path = PathBuilder::stroke(px(1.2));
                let mut phase = 0.0_f32;
                // Keep dash phase continuous when the guide crosses sampled segments.
                for pair in projected.windows(2) {
                    let a = point_for(pair[0]);
                    let b = point_for(pair[1]);
                    let dx = (b.x - a.x).as_f32();
                    let dy = (b.y - a.y).as_f32();
                    let length = dx.hypot(dy);
                    if !length.is_finite() || length <= 0.01 { continue; }
                    let along = |d: f32| point(a.x + px(dx * d / length), a.y + px(dy * d / length));
                    let mut d = 0.0_f32;
                    while d < length {
                        let drawing = phase < 3.;
                        let to = (d + if drawing { 3. - phase } else { 6. - phase }).min(length);
                        if to <= d { break; }
                        if drawing {
                            path.move_to(along(d));
                            path.line_to(along(to));
                        }
                        phase = if to < length { if drawing { 3. } else { 0. } } else { (phase + to - d) % 6. };
                        d = to;
                    }
                }
                if let Ok(path) = path.build() { window.paint_path(path, guide); }
            }
            if let Some(forecast) = &forecast {
                let a = point_for(forecast.from);
                let b = point_for(forecast.to);
                let dx = (b.x - a.x).as_f32();
                let dy = (b.y - a.y).as_f32();
                let length = dx.hypot(dy);
                if length.is_finite() && length > 0.01 {
                    let along = |d: f32| point(a.x + px(dx * d / length), a.y + px(dy * d / length));
                    let mut path = PathBuilder::stroke(px(1.2));
                    let mut d = 0.0_f32;
                    while d < length {
                        path.move_to(along(d));
                        path.line_to(along((d + 3.).min(length)));
                        d += 6.;
                    }
                    if forecast.depleted {
                        let r = px(2.5);
                        path.move_to(point(b.x - r, b.y));
                        path.line_to(point(b.x, b.y - r));
                        path.line_to(point(b.x + r, b.y));
                        path.line_to(point(b.x, b.y + r));
                        path.line_to(point(b.x - r, b.y));
                    }
                    if let Ok(path) = path.build() { window.paint_path(path, guide); }
                }
            }
        },
    ).w_full().h(height)
}
