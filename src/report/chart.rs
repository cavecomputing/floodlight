//! Line charts shared by the speed test, LAN speed, ping and trace reports: one or more series
//! over a numbered or timed axis, on a round scale from 0.

use super::pdf::{self, Font, Rgb};
use super::sheet::{BORDER, LEFT, SUBTLE, Sheet, WIDTH};

const CHART_HEIGHT: f32 = 90.0;
/// The chart's left column, where the scale's numbers go.
const SCALE: f32 = 64.0;

/// One result across the runs as a line in a card: a point a run, joined to the next, with the
/// scale on the left and the runs' times along the bottom. A run that didn't measure it leaves a
/// gap.
pub(super) fn chart(
    sheet: &mut Sheet,
    title: &str,
    times: &[&str],
    values: Vec<Option<f32>>,
    unit: &str,
    ink: Rgb,
) {
    shared_chart(sheet, title, times, &[(values, ink)], unit);
}

/// Several lines on one chart and one scale, each in its own colour, the nth value of each over
/// the nth time (the ping report's hosts). A single line gets a light wash under it; several
/// don't, since washes on top of each other would muddy the lines.
pub(super) fn shared_chart(
    sheet: &mut Sheet,
    title: &str,
    times: &[&str],
    series: &[(Vec<Option<f32>>, Rgb)],
    unit: &str,
) {
    if times.is_empty() {
        return;
    }
    // Several lines get twice the height, so lines close together still come apart.
    let height = CHART_HEIGHT * if series.len() > 1 { 2.0 } else { 1.0 };
    sheet.heading(title, height);
    let (x, y) = (LEFT, sheet.y);
    let pdf = &mut sheet.pdf;
    let (top, bottom) = (y + 16.0, y + height - 26.0);
    let (left, right) = (x + SCALE, x + WIDTH - 24.0);
    let most = series
        .iter()
        .flat_map(|(values, _)| values.iter().flatten())
        .copied()
        .filter(|value| value.is_finite())
        .fold(0.0, f32::max);
    let ceiling = scale_top(most);
    for share in [0.0, 0.5, 1.0] {
        let line = bottom - share * (bottom - top);
        pdf.line((left, line), (right, line), 0.5, BORDER);
        let label = format!("{} {unit}", ceiling * share);
        let label_left = left - 8.0 - pdf::width(Font::Mono, 6.0, &label);
        pdf.text(label_left, line + 2.0, Font::Mono, 6.0, SUBTLE, &label);
    }

    let step = (right - left) / (times.len() - 1).max(1) as f32;
    let at = |i: usize, value: f32| {
        (
            left + step * i as f32,
            bottom - value / ceiling * (bottom - top),
        )
    };
    // Every time would crowd the axis past a dozen runs; every few is enough to read it by.
    let every = times.len().div_ceil(12);
    for (i, time) in times.iter().enumerate().step_by(every) {
        let centre = left + step * i as f32;
        let label_left = centre - pdf::width(Font::Mono, 6.0, time) / 2.0;
        pdf.text(label_left, bottom + 14.0, Font::Mono, 6.0, SUBTLE, time);
    }
    // A light wash of the line's colour under each unbroken run of it.
    if let [(values, ink)] = series {
        let wash = faded(*ink);
        let mut run: Vec<(f32, f32)> = Vec::new();
        for (i, value) in values.iter().chain([&None]).enumerate() {
            match value {
                Some(value) => run.push(at(i, *value)),
                None => {
                    if run.len() > 1 {
                        let (first, last) = (run[0].0, run[run.len() - 1].0);
                        run.extend([(last, bottom), (first, bottom)]);
                        pdf.polygon(&run, wash);
                    }
                    run.clear();
                }
            }
        }
    }
    for (values, ink) in series {
        for (i, pair) in values.windows(2).enumerate() {
            if let [Some(from), Some(to)] = pair {
                pdf.line(at(i, *from), at(i + 1, *to), 1.1, *ink);
            }
        }
        for (i, value) in values.iter().enumerate() {
            if let Some(value) = value {
                let (cx, cy) = at(i, *value);
                pdf.bar(cx - 1.5, cy - 1.5, 3.0, 3.0, *ink);
            }
        }
    }
    sheet.y += height + 4.0;
}

/// The top of a chart's scale: 1, 2 or 5 times a power of ten, at or just above `most`.
fn scale_top(most: f32) -> f32 {
    if most <= 0.0 {
        return 1.0;
    }
    // Divided below 1 rather than multiplied, so the label reads 0.05 and not 0.049999997.
    let power = most.log10().floor() as i32;
    let times_power = |times: f32| match power {
        0.. => times * 10f32.powi(power),
        _ => times / 10f32.powi(-power),
    };
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(times_power)
        .find(|top| *top >= most)
        .unwrap_or(times_power(10.0))
}

/// A colour faded most of the way to white, for the wash under a chart's line.
fn faded((r, g, b): Rgb) -> Rgb {
    let fade = |part: u8| (part as f32 * 0.12 + 255.0 * 0.88) as u8;
    (fade(r), fade(g), fade(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_the_top_of_a_scale_up() {
        assert_eq!(scale_top(0.0), 1.0);
        assert_eq!(scale_top(241.3), 500.0);
        assert_eq!(scale_top(180.0), 200.0);
        assert_eq!(scale_top(12.5), 20.0);
        assert_eq!(scale_top(100.0), 100.0);
        // Loopback pings: the label has to print as written.
        assert_eq!(scale_top(0.03).to_string(), "0.05");
        assert_eq!(scale_top(0.004).to_string(), "0.005");
    }
}
