//! `story burndown --svg` (ST-202): the burndown report drawn as one static SVG, to paste into
//! a pull request, an issue or a report. Pure: it reads only the JSON report of `burndown`.

use serde_json::Value;

const WIDTH: f64 = 640.0;
const HEIGHT: f64 = 320.0;
const LEFT: f64 = 48.0;
const RIGHT: f64 = 16.0;
const TOP: f64 = 32.0;
const BOTTOM: f64 = 40.0;

/// One `<svg>` with a remaining line (a point per day up to the report's `as_of`) and an ideal
/// line (a point per sprint day). No script, no external reference.
pub(crate) fn render(report: &Value) -> String {
    let rows = report["rows"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let value = |row: &Value, key: &str| row[key].as_f64();
    let top = rows
        .iter()
        .flat_map(|r| [value(r, "scope"), value(r, "ideal"), value(r, "remaining")])
        .flatten()
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let span = (rows.len().max(2) - 1) as f64;
    let x = |i: usize| LEFT + (WIDTH - LEFT - RIGHT) * i as f64 / span;
    let y = |v: f64| TOP + (HEIGHT - TOP - BOTTOM) * (1.0 - v / top);
    let line = |key: &str| -> String {
        rows.iter()
            .enumerate()
            .filter_map(|(i, r)| Some(format!("{:.1},{:.1}", x(i), y(value(r, key)?))))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let id = text(&report["sprint"]["id"]);
    let window = text(&report["window"]);
    let first = rows.first().map(|r| text(&r["day"])).unwrap_or_default();
    let last = rows.last().map(|r| text(&r["day"])).unwrap_or_default();
    let base = HEIGHT - BOTTOM;
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 320" width="640" height="320" role="img" aria-label="Burndown {id}, {window}" font-family="sans-serif" font-size="12">"#,
            "\n<title>Burndown {id}, {window}, points</title>",
            "\n<rect width=\"640\" height=\"320\" fill=\"#ffffff\"/>",
            "\n<text x=\"{left}\" y=\"20\" fill=\"#222222\">Burndown {id} ({window}), points</text>",
            "\n<line x1=\"{left}\" y1=\"{base}\" x2=\"{right}\" y2=\"{base}\" stroke=\"#999999\"/>",
            "\n<line x1=\"{left}\" y1=\"{top_y}\" x2=\"{left}\" y2=\"{base}\" stroke=\"#999999\"/>",
            "\n<text x=\"{label_x}\" y=\"{top_label}\" text-anchor=\"end\" fill=\"#555555\">{top}</text>",
            "\n<text x=\"{label_x}\" y=\"{base}\" text-anchor=\"end\" fill=\"#555555\">0</text>",
            "\n<text x=\"{left}\" y=\"{date_y}\" fill=\"#555555\">{first}</text>",
            "\n<text x=\"{right}\" y=\"{date_y}\" text-anchor=\"end\" fill=\"#555555\">{last}</text>",
            "\n<polyline class=\"ideal\" points=\"{ideal}\" fill=\"none\" stroke=\"#999999\" stroke-dasharray=\"4 4\"/>",
            "\n<polyline class=\"remaining\" points=\"{remaining}\" fill=\"none\" stroke=\"#1f6feb\" stroke-width=\"2\"/>",
            "\n</svg>\n"
        ),
        id = id,
        window = window,
        left = LEFT,
        right = WIDTH - RIGHT,
        base = base,
        top_y = TOP,
        label_x = LEFT - 6.0,
        top_label = TOP + 4.0,
        top = crate::js_number::to_string(top),
        date_y = HEIGHT - 16.0,
        first = first,
        last = last,
        ideal = line("ideal"),
        remaining = line("remaining"),
    )
}

/// A report string, escaped for SVG text and attributes.
fn text(v: &Value) -> String {
    v.as_str()
        .unwrap_or_default()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn days_after_today_have_no_remaining_point_and_text_is_escaped() {
        let report = json!({
            "sprint": {"id": "2026-S01"},
            "window": "a<b",
            "rows": [
                {"day": "2026-11-02", "scope": 8, "remaining": 8, "ideal": 8},
                {"day": "2026-11-03", "scope": 8, "remaining": 3, "ideal": 4},
                {"day": "2026-11-04", "scope": 8, "remaining": null, "ideal": 0},
            ],
        });
        let svg = render(&report);
        let points = |class: &str| {
            let at = svg.find(&format!("class=\"{class}\" points=\"")).unwrap() + class.len() + 17;
            svg[at..at + svg[at..].find('"').unwrap()]
                .split_whitespace()
                .count()
        };
        assert_eq!(points("remaining"), 2);
        assert_eq!(points("ideal"), 3);
        assert!(svg.contains("a&lt;b") && !svg.contains("a<b"));
    }
}
