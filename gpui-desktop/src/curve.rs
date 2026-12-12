//! Screen-space equivalent of Electron's smoothChartPath. Each call receives
//! a single continuous run. The current and next slopes are enough to stream it.
type Point = (f32, f32);

fn slope(a: Point, b: Point) -> f32 {
    if b.0 <= a.0 { return 0.; }
    (b.1 - a.1) / (b.0 - a.0)
}

pub fn segments(mut points: impl Iterator<Item = Point>, mut emit: impl FnMut(Point, Point, Point)) {
    let (Some(mut a), Some(mut b)) = (points.next(), points.next()) else { return };
    let mut left = slope(a, b);
    loop {
        let next = points.next();
        let current = slope(a, b);
        let right = match next {
            None => current,
            Some(c) => {
                let following = slope(b, c);
                if current.signum() == following.signum() {
                    current.signum() * current.abs().min(following.abs())
                } else { 0. }
            }
        };
        let d = (b.0 - a.0) / 3.;
        emit((a.0 + d, a.1 + left * d), (b.0 - d, b.1 - right * d), b);
        let Some(c) = next else { break };
        left = right;
        a = b;
        b = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irregular_runs_keep_peaks_plateaus_and_original_endpoints() {
        let points = [(1., 2.), (2., 5.), (12., 8.), (12.1, 0.), (15., 0.), (20., 4.)];
        let mut i = 0;
        segments(points.into_iter(), |a, b, end| {
            let start = points[i];
            i += 1;
            assert_eq!(end, points[i]);
            assert!(start.0 <= a.0 && a.0 <= b.0 && b.0 <= end.0);
            let ys = [start.1, a.1, b.1, end.1];
            assert!(ys.is_sorted() || ys.windows(2).all(|w| w[0] >= w[1]));
            if i == 1 { assert!((b.1 - 4.9).abs() < 1e-5); }
            if i == 2 { assert_eq!(b.1, 8.); }
        });
        assert_eq!(i, points.len() - 1);
        segments([(1., 2.)].into_iter(), |_, _, _| panic!("isolated point"));
        segments([(1., 3.), (1., 0.)].into_iter(), |a, b, _| {
            assert!(a.1.is_finite() && b.1.is_finite());
        });
    }
}
