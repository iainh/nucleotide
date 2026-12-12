// ABOUTME: Connected selection contours following Zigonaut's SelectionShape.swift
// ABOUTME: Rounds exterior corners and concave steps without seams between rows

use gpui::{Bounds, Path, PathBuilder, Pixels, Point, point, px};

/// A contour corner, rounded by a quadratic curve from `before` to `after`.
#[derive(Clone, Copy, Debug)]
struct RoundedCorner {
    before: Point<Pixels>,
    corner: Point<Pixels>,
    after: Point<Pixels>,
}

/// Each selection contributes at most one interval per visual row. Adjacent
/// rows connect only when their horizontal intervals positively overlap.
pub(crate) fn selection_paths(
    rows: &[Bounds<Pixels>],
    cell_width: Pixels,
    line_height: Pixels,
    viewport: Bounds<Pixels>,
) -> Vec<Path> {
    selection_outlines(rows, cell_width, line_height, viewport)
        .into_iter()
        .filter_map(|outline| {
            let mut builder = PathBuilder::fill();
            for (i, corner) in outline.iter().enumerate() {
                if i == 0 {
                    builder.move_to(corner.before);
                } else {
                    builder.line_to(corner.before);
                }
                builder.curve_to(corner.after, corner.corner);
            }
            builder.close();
            builder.build().ok()
        })
        .collect()
}

fn selection_outlines(
    rows: &[Bounds<Pixels>],
    cell_width: Pixels,
    line_height: Pixels,
    viewport: Bounds<Pixels>,
) -> Vec<Vec<RoundedCorner>> {
    let radius = (line_height * 0.15).min(cell_width * 0.25).max(px(0.0));
    let rows: Vec<_> = rows
        .iter()
        .map(|row| row.intersect(&viewport))
        .filter(|row| row.size.width > px(0.0) && row.size.height > px(0.0))
        .collect();
    let mut outlines = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let mut end = start + 1;
        while end < rows.len() {
            let previous = rows[end - 1];
            let next = rows[end];
            if (previous.bottom() - next.top()).abs() > px(0.01)
                || previous.left().max(next.left()) >= previous.right().min(next.right())
            {
                break;
            }
            end += 1;
        }
        let component = &rows[start..end];
        let first = component[0];
        let last = component[component.len() - 1];
        let mut contour = vec![first.origin, point(first.right(), first.top())];
        for pair in component.windows(2) {
            if pair[0].right() != pair[1].right() {
                contour.push(point(pair[0].right(), pair[1].top()));
                contour.push(point(pair[1].right(), pair[1].top()));
            }
        }
        contour.push(point(last.right(), last.bottom()));
        contour.push(point(last.left(), last.bottom()));
        for pair in component.windows(2).rev() {
            if pair[0].left() != pair[1].left() {
                contour.push(point(pair[1].left(), pair[1].top()));
                contour.push(point(pair[0].left(), pair[1].top()));
            }
        }
        let mut outline = Vec::with_capacity(contour.len());
        for i in 0..contour.len() {
            let corner = contour[i];
            let inset = |neighbor: Point<Pixels>| {
                let delta = neighbor - corner;
                let distance = delta.x.abs() + delta.y.abs();
                let r = if corner.y == viewport.top() || corner.y == viewport.bottom() {
                    px(0.0)
                } else {
                    radius.min(distance * 0.5)
                };
                corner + delta * (f32::from(r) / f32::from(distance))
            };
            let before = inset(contour[(i + contour.len() - 1) % contour.len()]);
            let after = inset(contour[(i + 1) % contour.len()]);
            outline.push(RoundedCorner {
                before,
                corner,
                after,
            });
        }
        outlines.push(outline);
        start = end;
    }
    outlines
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn paths(rows: &[Bounds<Pixels>]) -> Vec<Vec<RoundedCorner>> {
        selection_outlines(rows, px(8.0), px(20.0), rect(0.0, 0.0, 200.0, 200.0))
    }

    /// Flattens each rounded corner into line segments, as the rasterizer would.
    fn polygon(outline: &[RoundedCorner]) -> Vec<(f32, f32)> {
        let mut points = Vec::new();
        for corner in outline {
            for step in 0..=16 {
                let t = step as f32 / 16.0;
                let along = |a: Pixels, c: Pixels, b: Pixels| {
                    let (a, c, b) = (f32::from(a), f32::from(c), f32::from(b));
                    (1.0 - t) * (1.0 - t) * a + 2.0 * (1.0 - t) * t * c + t * t * b
                };
                points.push((
                    along(corner.before.x, corner.corner.x, corner.after.x),
                    along(corner.before.y, corner.corner.y, corner.after.y),
                ));
            }
        }
        points
    }

    fn covers(outlines: &[Vec<RoundedCorner>], p: (f32, f32)) -> bool {
        outlines.iter().any(|outline| {
            let points = polygon(outline);
            let mut inside = false;
            for (i, a) in points.iter().enumerate() {
                let b = points[(i + 1) % points.len()];
                if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0)
                {
                    inside = !inside;
                }
            }
            inside
        })
    }

    fn bounds(outline: &[RoundedCorner]) -> Bounds<Pixels> {
        let points = polygon(outline);
        let min = |f: fn(&(f32, f32)) -> f32| points.iter().map(f).fold(f32::MAX, f32::min);
        let max = |f: fn(&(f32, f32)) -> f32| points.iter().map(f).fold(f32::MIN, f32::max);
        let (left, top) = (min(|p| p.0), min(|p| p.1));
        rect(left, top, max(|p| p.0) - left, max(|p| p.1) - top)
    }

    #[test]
    fn joins_only_adjacent_positive_overlaps() {
        let joined = paths(&[rect(10.0, 20.0, 30.0, 20.0), rect(20.0, 40.0, 30.0, 20.0)]);
        assert_eq!(joined.len(), 1);
        assert!(covers(&joined, (25.0, 40.0)));
        for second in [
            rect(40.0, 40.0, 20.0, 20.0),
            rect(50.0, 40.0, 20.0, 20.0),
            rect(10.0, 60.0, 30.0, 20.0),
        ] {
            assert_eq!(paths(&[rect(10.0, 20.0, 30.0, 20.0), second]).len(), 2);
        }
    }

    #[test]
    fn concave_steps_and_narrow_endpoints() {
        let shape = paths(&[rect(10.0, 20.0, 30.0, 20.0), rect(20.0, 40.0, 21.0, 20.0)]);
        assert!(covers(&shape, (19.75, 40.25)));
        assert!(!covers(&shape, (19.0, 45.0)));
        assert!(covers(&shape, (40.25, 45.0)));
        assert!(!covers(&shape, (10.1, 20.1)));
        let narrow = paths(&[rect(50.0, 20.0, 1.0, 20.0)]);
        assert!(covers(&narrow, (50.5, 30.0)));
        assert!(!covers(&narrow, (49.9, 30.0)));
    }

    #[test]
    fn clipped_ends_are_square_and_fractional_rows_connect() {
        let shape = selection_outlines(
            &[rect(10.0, -10.0, 30.0, 220.0)],
            px(8.0),
            px(20.0),
            rect(0.0, 0.0, 200.0, 200.0),
        );
        assert!(covers(&shape, (10.1, 0.1)));
        assert!(covers(&shape, (39.9, 199.9)));
        assert_eq!(bounds(&shape[0]), rect(10.0, 0.0, 30.0, 200.0));
        assert!(paths(&[]).is_empty());
        assert_eq!(
            paths(&[
                rect(10.0, 20.0, 30.0, 20.3),
                rect(10.0, 40.300003, 30.0, 20.3)
            ])
            .len(),
            1
        );
    }
}
