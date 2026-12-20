//! GPUI drawing for chart data computed by the model layer.
use crate::chart_parity::{BalanceForecast, MeanEcho, plot_y};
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
    logarithmic_max: Option<f64>,
    now_marker: Option<(f32, f32)>,
    is_balance: bool,
    daily_bars: Vec<(f32, f32, f32)>,
    daily_percentage: bool,
    estimated_start: Option<(f32, f32)>,
    backfill: bool,
    history_boundaries: Vec<f32>,
    projected: Vec<(f32, f32)>,
    budget_opacity: f32,
    mean_echo: Option<MeanEcho>,
) -> impl IntoElement {
    let area = tone.alpha(0.17);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let point_for = |(x, y): (f32, f32)| point(
                bounds.origin.x + bounds.size.width * x,
                bounds.origin.y + bounds.size.height * plot_y(y, logarithmic_max),
            );
            for &x in &history_boundaries {
                if x <= 0. { continue; }
                let mut grid = PathBuilder::stroke(px(1.));
                grid.move_to(point_for((x, 0.)));
                grid.line_to(point_for((x, 1.)));
                if let Ok(path) = grid.build() { window.paint_path(path, rgba(0x565b6590)); }
            }
            let mut zero = PathBuilder::stroke(px(1.));
            for &(left, right, height) in &daily_bars {
                let top = if daily_percentage {
                    bounds.origin.y + bounds.size.height * (0.94 - 0.88 * height)
                } else { point_for((left, height)).y };
                let bottom = point_for((left, 0.)).y;
                let x0 = point_for((left, 0.)).x;
                let x1 = point_for((right, 0.)).x;
                let mut fill = PathBuilder::fill();
                fill.move_to(point(x0, bottom)); fill.line_to(point(x0, top));
                fill.line_to(point(x1, top)); fill.line_to(point(x1, bottom)); fill.close();
                if let Ok(path) = fill.build() { window.paint_path(path, rgba(0x43d28a30)); }
                let mut edge = PathBuilder::stroke(px(1.2));
                edge.move_to(point(x0, bottom)); edge.line_to(point(x0, top));
                edge.line_to(point(x1, top)); edge.line_to(point(x1, bottom));
                if let Ok(path) = edge.build() { window.paint_path(path, rgba(0x43d28ac7)); }
            }
            for fraction in [0.0_f32, 0.5] {
                let y = bounds.top() + bounds.size.height * fraction;
                let mut grid = PathBuilder::stroke(px(1.));
                grid.move_to(point(bounds.left(), y));
                grid.line_to(point(bounds.right(), y));
                if let Ok(path) = grid.build() { window.paint_path(path, axis.alpha(0.09)); }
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
                        paint_dashed(window, from, to, axis);
                    }
                    BreakKind::Event { gap, .. } => {
                        // A balance event after missing samples marks the returned
                        // observation; it cannot show a measured jump.
                        if !gap && break_.to.1 > break_.from.1 {
                            let mut line = PathBuilder::stroke(px(1.6));
                            line.move_to(point(to.x, from.y)); line.line_to(to);
                            if let Ok(path) = line.build() { window.paint_path(path, tone); }
                        }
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
            // Build the stroke and fill from exactly the same screen-space
            // control points, after applying the optional logarithmic scale.
            for run in series.iter() {
                let Some(&sample) = run.first() else { continue };
                let first = point_for(sample);
                let mut stroke = PathBuilder::stroke(px(1.5));
                stroke.move_to(first);
                if run.len() == 1 {
                    stroke.line_to(point(first.x + px(0.5), first.y));
                } else {
                    let mut fill = PathBuilder::fill();
                    fill.move_to(first);
                    let points = run.iter().copied().map(point_for).map(|p| (p.x.as_f32(), p.y.as_f32()));
                    let pixel = |(x, y)| point(px(x), px(y));
                    crate::curve::segments(points, |a, b, to| {
                        stroke.cubic_bezier_to(pixel(to), pixel(a), pixel(b));
                        fill.cubic_bezier_to(pixel(to), pixel(a), pixel(b));
                    });
                    fill.line_to(point_for((run[run.len() - 1].0, 0.)));
                    fill.line_to(point_for((sample.0, 0.)));
                    fill.close();
                    if let Ok(path) = fill.build() { window.paint_path(path, area); }
                }
                if let Ok(path) = stroke.build() { window.paint_path(path, tone); }
            }
            if is_balance {
                if let Some(first) = series.first().and_then(|run| run.first()) {
                    let estimated = backfill.then_some(estimated_start).flatten();
                    let origin = estimated.unwrap_or(*first);
                    let a = point_for((origin.0, 0.));
                    let b = point_for(origin);
                    if estimated.is_some() && origin.0 > 0. {
                        let mut initial_balance = PathBuilder::fill();
                        initial_balance.move_to(point_for((0., 0.)));
                        initial_balance.line_to(point_for((0., 1.)));
                        initial_balance.line_to(b);
                        initial_balance.line_to(a);
                        initial_balance.close();
                        if let Ok(path) = initial_balance.build() { window.paint_path(path, area); }
                    }
                    let mut start = PathBuilder::stroke(px(1.6));
                    if estimated.is_some() {
                        start.move_to(point_for((0., 0.)));
                        start.line_to(point_for((0., 1.)));
                        if origin.0 > 0. { start.line_to(b); }
                    } else {
                        start.move_to(a); start.line_to(b);
                    }
                    if let Ok(path) = start.build() { window.paint_path(path, tone); }
                    if estimated.is_some() {
                        let end = point_for(*first);
                        let zero = point_for((0., 0.)).y;
                        let mut fill = PathBuilder::fill();
                        fill.move_to(b); fill.line_to(end); fill.line_to(point(end.x, zero));
                        fill.line_to(point(b.x, zero)); fill.close();
                        if let Ok(path) = fill.build() { window.paint_path(path, axis.alpha(0.09)); }
                        paint_dashed(window, b, end, axis);
                    }
                }
            } else {
                for pair in series.windows(2) {
                    for sample in [pair[0].last(), pair[1].first()].into_iter().flatten() {
                        let mut edge = PathBuilder::stroke(px(1.6));
                        edge.move_to(point_for((sample.0, 0.))); edge.line_to(point_for(*sample));
                        if let Ok(path) = edge.build() { window.paint_path(path, axis); }
                    }
                }
            }
            if let Some((x, y)) = now_marker {
                let mut outline = PathBuilder::stroke(px(3.));
                outline.move_to(point_for((x, 0.))); outline.line_to(point_for((x, y)));
                if let Ok(path) = outline.build() { window.paint_path(path, rgba(0x15191faa)); }
                let mut marker = PathBuilder::stroke(px(1.));
                marker.move_to(point_for((x, 0.))); marker.line_to(point_for((x, y)));
                if let Ok(path) = marker.build() { window.paint_path(path, rgba(0xffffffbb)); }
            }
            if let Some(echo) = mean_echo {
                // A subdued reference across the measured interval makes the
                // current required pace comparable to past usage, even in log mode.
                paint_dashed(window, point_for((0., echo.value)), point_for((echo.end, echo.value)), guide.alpha(0.48));
            }
            if budget_opacity > 0. && projected.len() >= 2 {
                // The fill uses the exact guide coordinates (including log scale).
                // Close at the actual target rather than the right edge of the chart.
                let mut fill = PathBuilder::fill();
                fill.move_to(point_for((projected[0].0, 0.)));
                for &p in &projected { fill.line_to(point_for(p)); }
                fill.line_to(point_for((projected[projected.len() - 1].0, 0.)));
                fill.close();
                if let Ok(path) = fill.build() { window.paint_path(path, guide.alpha(budget_opacity)); }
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

fn paint_dashed(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>, color: Rgba) {
    let dx = (to.x - from.x).as_f32();
    let dy = (to.y - from.y).as_f32();
    let length = dx.hypot(dy);
    if !length.is_finite() || length <= 0.01 { return; }
    let point_at = |d: f32| point(from.x + px(dx * d / length), from.y + px(dy * d / length));
    let mut path = PathBuilder::stroke(px(1.4));
    let mut distance = 0.;
    while distance < length {
        path.move_to(point_at(distance));
        path.line_to(point_at((distance + 2.).min(length)));
        distance += 3.5;
    }
    if let Ok(path) = path.build() { window.paint_path(path, color); }
}
