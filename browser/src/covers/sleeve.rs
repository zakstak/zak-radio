//! Original, deterministic sleeves for songs without a cover. The same song
//! keeps its colors, horizon and reflection in the queue, player and Library.
use crate::dom::{class, style};
use std::fmt::Write;
use web_sys::Element;

// Zenith, sky, horizon, sun, foreground.
const PALETTES: [[&str; 5]; 8] = [
    ["#171747", "#616fe0", "#f9a7a4", "#fff0d9", "#10112d"],
    ["#152545", "#4487ba", "#ffc592", "#fff9d7", "#0b1b38"],
    ["#2b1637", "#d25862", "#ffb36f", "#fff3b2", "#201327"],
    ["#182b45", "#398e96", "#f1ddac", "#fff2cc", "#0a2231"],
    ["#21164b", "#8d66dd", "#ffaf9e", "#fff1cf", "#110f33"],
    ["#18273c", "#568abf", "#b4e5ff", "#edffff", "#101c32"],
    ["#381531", "#a3356d", "#ffadb3", "#ffe4bd", "#200e2a"],
    ["#072841", "#0b8694", "#9de6cb", "#e2ffdf", "#071c33"],
];

// The sky varies independently of the landscape and palette.
fn sky_object(art: &mut String, variant: u32, x: i32, y: i32, radius: i32) {
    match variant {
        0 => {
            let _ = write!(
                art,
                r#"<path transform="translate({x} {y})" d="M-8-29a28 28 0 1 0 33 34 24 24 0 0 1-33-34Z"/>"#
            );
        }
        1 => {
            let _ = write!(
                art,
                r#"<g transform="translate({x} {y}) rotate(-22)">
                <circle r="29"/><g fill="none" stroke="currentColor">
                <ellipse rx="57" ry="9" stroke-width="3"/>
                <ellipse rx="64" ry="12"/></g></g>"#
            );
        }
        _ => {
            let _ = write!(art, r#"<circle cx="{x}" cy="{y}" r="{radius}"/>"#);
        }
    }
}

fn skyline(art: &mut String, ink: &str, pick: &mut impl FnMut(i32) -> i32) {
    for (base, opacity) in [(78, ".45"), (98, "1")] {
        let mut x = 0;
        while x < 200 {
            let width = 8 + pick(16);
            let y = base + pick(46);
            let _ = write!(
                art,
                r#"<path fill="{ink}" opacity="{opacity}" d="M{x} 200V{y}h{width}V200Z"/>"#
            );
            if base == 98 {
                art.push_str(r#"<path opacity=".62" d=""#);
                for row in (y + 5..174).step_by(6) {
                    let _ = write!(art, "M{} {row}h2v2h-2Z", x + 2 + pick(width - 5));
                }
                art.push_str(r#""/>"#);
            }
            x += width;
        }
    }
}

pub fn paint(target: &Element, key: &str) -> &'static str {
    let mut seed = key.bytes().fold(0x811c9dc5_u32, |n, b| {
        (n ^ u32::from(b)).wrapping_mul(0x01000193)
    });
    let [zenith, sky, horizon, sun, ink] = PALETTES[seed as usize % PALETTES.len()];
    let scene = seed % 3;
    let variant = (seed >> 8) % 4;
    let city = (seed >> 16).is_multiple_of(5);
    let mut pick = |n: i32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as i32 % n
    };
    let x = 59 + pick(83);
    let y = 58 + pick(29);
    let radius = 20 + pick(23);
    class(target, "has-art-seed", true);
    style(
        target,
        "--sky",
        &format!("linear-gradient({zenith}, {sky} 33%, {horizon} 61%, {sky} 69%, {ink})"),
    );
    style(
        target,
        "--glow",
        &format!(
            "radial-gradient(circle at {}% {}%, {horizon} 0%, transparent 58%)",
            x / 2,
            y / 2
        ),
    );

    // Only palette constants and numeric coordinates enter the markup.
    let mut art = format!(
        r#"<svg class="sleeve" viewBox="0 0 200 200" aria-hidden="true" color="{sun}" fill="{sun}"><path opacity=".8" d=""#
    );
    for _ in 0..36 {
        let _ = write!(art, "M{} {}h1v1h-1z", pick(200), pick(63));
    }
    art.push_str(r#""/>"#);
    sky_object(&mut art, variant, x, y, radius);
    if city {
        skyline(&mut art, ink, &mut pick);
    } else if scene == 2 {
        // Wind-shaped dunes and a fine crest of reflected light.
        for i in 0..6 {
            let peak = 20 + pick(61);
            let v = 80 + i * 18;
            let _ = write!(
                art,
                r#"<path fill="{ink}" opacity=".5" stroke="{horizon}" stroke-width=".7" d="M-2 {v}q{peak} -29 102 0t102 5V202H-2Z"/>"#
            );
        }
    } else {
        // A sequence of ridgelines converging toward the light on the water.
        for (depth, opacity) in [(0, ".32"), (1, ".54"), (2, ".88")] {
            let mut height = 0;
            let _ = write!(art, r#"<path fill="{ink}" opacity="{opacity}" d="M0 126"#);
            for step in 0..=50 {
                height = (height + pick(11) - 5).clamp(-15, 15);
                let u = step * 4;
                let v = 100 + 12 * depth - (u - x).abs() / 3 + height;
                let _ = write!(art, "L{u} {}", v.min(126));
            }
            art.push_str(r#"V126Z"/>"#);
        }
        if scene == 0 {
            // Two overlapping stands of pines.
            for (base, opacity) in [(140, ".68"), (168, "1")] {
                let _ = write!(art, r#"<path fill="{ink}" opacity="{opacity}" d=""#);
                for u in (0..=205).step_by(10) {
                    let top = base - pick(24) - (u - x).abs() / 3;
                    let _ = write!(
                        art,
                        "M{u} {top}l4 12-2 -1 4 10-3 -1 6 12-3 -1V200h-12V{}l-3 1 6 -12-3 1 4 -10-2 1z",
                        top + 31
                    );
                }
                art.push_str(r#""/>"#);
            }
        } else {
            art.push_str(r#"<path opacity=".68" d="M0 126h200v.6H0z"#);
            for i in 0..32 {
                let width = 3 + pick(22 - i / 2);
                let u = x - width / 2 + pick(4 + i) - i / 2;
                let _ = write!(art, "M{u} {}h{width}l-3 1z", 128 + i * 2);
            }
            let _ = write!(
                art,
                r#""/><path fill="{ink}" d="M0 134l44 10 27 14-28 3 56 24 38 15H0zM200 146l-42 11-21 13 18 2-31 28h76z"/>"#
            );
        }
    }
    // A quiet wash and the station mark distinguish these from supplied covers.
    art.push_str(
        r##"<path fill="#101427" opacity=".13" d="M0 0h200v200H0z"/>
        <g opacity=".72"><circle cx="16" cy="173" r="2"/><circle cx="16" cy="180" r="2"/>
        <circle cx="16" cy="187" r="2"/><circle cx="24" cy="180" r="2"/></g></svg>"##,
    );
    target.set_inner_html(&art);
    sky
}
