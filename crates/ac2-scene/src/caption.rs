//! A plot's caption: the one line saying what the plot shows, the same in every pane. It
//! names the measurement's inputs by their names first (which channels feed the curves is
//! what a plot is most often misread by), then only what changes how the plot reads (a
//! window, a span, a stopped or stale curve). It sits on the plot's top line at the right,
//! where the unit or the plot's title leaves room at the left, in the dim small text.

use crate::canvas::{anchor, cut_to, label, text_width};
use crate::primitives::{HAlign, Layer, Rect, VAlign};
use crate::theme::Theme;
use crate::view::PlotChrome;

/// A measurement's inputs as its caption names them. With a reference, the path the signal
/// takes, the reference first as a new transfer's name has it: `Loop return → Room mic`;
/// alone, the input: `Room mic`. Several inputs read together are listed: `Mic 1, Mic 2`.
pub fn inputs<S: AsRef<str>>(reference: Option<&str>, measured: &[S]) -> String {
    let measured = measured
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    match reference.filter(|r| !r.is_empty()) {
        Some(r) if !measured.is_empty() => format!("{r} → {measured}"),
        Some(r) => r.to_owned(),
        None => measured,
    }
}

/// `parts` that say something, joined as every caption joins them.
pub fn line<S: AsRef<str>>(parts: &[S]) -> String {
    parts
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A caption by what each part may lose when the pane is narrow. The `inputs` lead and the
/// `tags` end it; the `details` between them come as forms, longest first, each a shorter
/// say of the last (the pane's own rule of which detail goes first). A narrow pane takes
/// the first form that fits, then none, then the inputs cut inside with an ellipsis. The
/// tags are in every form and never cut mid-word; only where they alone are wider than the
/// room do they go, whole, the lowest [`tag_priority`] first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caption {
    pub inputs: String,
    /// Longest first; an empty form is no details.
    pub details: Vec<String>,
    /// `stopped`, `STALE 3.2 s`, `CLIPPED`, and what else must survive any width.
    pub tags: Vec<String>,
}

impl Caption {
    /// Inputs `inputs` alone.
    pub fn of_inputs(inputs: &str) -> Self {
        Self {
            inputs: inputs.to_owned(),
            ..Self::default()
        }
    }

    /// The longest form: every part.
    pub fn full(&self) -> String {
        self.with(
            &self.inputs,
            self.details.first().map_or("", String::as_str),
        )
    }

    fn with(&self, inputs: &str, details: &str) -> String {
        let mut parts = vec![inputs, details];
        parts.extend(self.tags.iter().map(String::as_str));
        line(&parts)
    }

    /// The longest form no wider than `room` at `font`: the details shortened, then gone,
    /// then the inputs cut; the tags alone when even an ellipsis of the inputs does not
    /// fit; then fewer tags, each dropped whole, the lowest [`tag_priority`] first (of
    /// two alike, the one listed later), until they fit or none is left.
    pub fn fit(&self, room: f32, font: f32) -> String {
        let fits = |s: &str| text_width(s, font) <= room;
        for d in self.details.iter().map(String::as_str).chain([""]) {
            let s = self.with(&self.inputs, d);
            if fits(&s) {
                return s;
            }
        }
        let tail = self.with("", "");
        if !self.inputs.is_empty() {
            let sep = if tail.is_empty() {
                0.0
            } else {
                text_width(" · ", font)
            };
            let left = room - text_width(&tail, font) - sep;
            let cut = cut_to(&self.inputs, left.max(0.0), font);
            // An ellipsis alone names nothing.
            if cut.chars().count() > 1 && fits(&self.with(&cut, "")) {
                return self.with(&cut, "");
            }
        }
        let mut tags: Vec<&str> = self.tags.iter().map(String::as_str).collect();
        while !tags.is_empty() && !fits(&line(&tags)) {
            let Some(low) = (0..tags.len()).rev().min_by_key(|i| tag_priority(tags[*i])) else {
                break;
            };
            tags.remove(low);
        }
        line(&tags)
    }
}

/// How long a caption's tag stays as the pane narrows, higher longest: `CLIPPED` and
/// `STALE …` outrank every other (`stopped`, the IR view's time origin, the 3D view's
/// note). A clipped or stale curve reads as a sound, current one without its tag; a
/// stopped one still shows what it measured, and the origin and the note say how to read
/// the axes, which the axis labels partly say too. A second figure of the delay the origin
/// names goes first: the first one stands without it.
pub fn tag_priority(tag: &str) -> u8 {
    if tag == "CLIPPED"
        || tag.starts_with("STALE")
        || tag.ends_with("at capture")
        || tag.ends_with(crate::cross_rig::CLOCKS_LOST)
    {
        2
    } else if !tag.ends_with("without stated device latency") {
        1
    } else {
        0
    }
}

/// Where a caption's text starts below the plot's top edge.
const TOP: f32 = 4.0;

/// The room a caption has on `plot`'s top line, clear of `left` (where the unit or the
/// title on the same line ends).
pub(crate) fn room(plot: Rect, left: f32) -> f32 {
    (plot.right() - 6.0 - (left + 12.0)).max(0.0)
}

/// Draws `caption` on the caption's place in `plot`, fitted ([`Caption::fit`]) to end clear
/// of `left`, on `layer`, unless `chrome` leaves captions out. The text as drawn.
pub(crate) fn draw(
    layer: &mut Layer,
    caption: &Caption,
    plot: Rect,
    left: f32,
    chrome: PlotChrome,
    theme: &Theme,
) -> String {
    if !chrome.caption() {
        return String::new();
    }
    let shown = caption.fit(room(plot, left), theme.small_font_size);
    place(layer, &shown, plot, chrome, theme);
    shown
}

/// Draws `text`, a caption already fitted, at the right of `plot`'s top line on `layer`,
/// unless `chrome` leaves captions out.
pub(crate) fn place(layer: &mut Layer, text: &str, plot: Rect, chrome: PlotChrome, theme: &Theme) {
    if chrome.caption() && !text.is_empty() {
        layer.labels.push(label(
            text.to_owned(),
            [plot.right() - 6.0, plot.y + TOP],
            anchor(HAlign::Right, VAlign::Top),
            theme.small_font_size,
            theme.text_dim,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_read_reference_to_measured_by_name() {
        assert_eq!(
            inputs(Some("Loop return"), &["Room mic"]),
            "Loop return → Room mic"
        );
        assert_eq!(inputs(None, &["Room mic"]), "Room mic");
        assert_eq!(
            inputs(Some("Output 1"), &["Mic 1", "Mic 2"]),
            "Output 1 → Mic 1, Mic 2"
        );
        assert_eq!(inputs::<&str>(None, &[]), "");
        assert_eq!(line(&["Room mic", "", "last 30 s"]), "Room mic · last 30 s");
    }

    #[test]
    fn a_caption_is_cut_to_the_room_beside_the_unit() {
        let theme = Theme::dark();
        let plot = Rect::new(0.0, 0.0, 300.0, 200.0);
        let mut layer = Layer::default();
        let long = Caption {
            inputs: "Loop return → Room mic".into(),
            details: vec!["a very long note that cannot fit beside the unit".into()],
            tags: vec![],
        };
        let shown = draw(&mut layer, &long, plot, 120.0, PlotChrome::Full, &theme);
        assert!(text_width(&shown, theme.small_font_size) <= 300.0 - 6.0 - 132.0);
        let l = &layer.labels[0];
        assert_eq!((l.pos, l.color), ([294.0, 4.0], theme.text_dim));
    }

    /// At every width the state tags are there whole: the details shorten and go first,
    /// then the inputs are cut inside with an ellipsis; at the narrowest the tags alone.
    #[test]
    fn a_narrow_caption_keeps_its_tags() {
        let font = Theme::dark().small_font_size;
        let c = Caption {
            inputs: "Loop return → Room mic".into(),
            details: vec!["Hann window · cal 15.0 mV/Pa".into(), "cal".into()],
            tags: vec!["stopped".into(), "CLIPPED".into()],
        };
        let full = c.full();
        assert_eq!(
            full,
            "Loop return → Room mic · Hann window · cal 15.0 mV/Pa · stopped · CLIPPED"
        );
        let w = |s: &str| text_width(s, font);
        assert_eq!(c.fit(w(&full), font), full);
        assert_eq!(
            c.fit(w(&full) - 1.0, font),
            "Loop return → Room mic · cal · stopped · CLIPPED"
        );
        assert_eq!(
            c.fit(w("Loop return → Room mic · stopped · CLIPPED"), font),
            "Loop return → Room mic · stopped · CLIPPED"
        );
        let cut = c.fit(w("Loop return → Room mic · stopped · CLIPPED") - 1.0, font);
        assert!(cut.ends_with("… · stopped · CLIPPED"), "{cut}");
        assert!(cut.starts_with("Loop"), "{cut}");
        assert_eq!(
            c.fit(w("stopped · CLIPPED") + 2.0, font),
            "stopped · CLIPPED"
        );
        // Narrower than the tags: `stopped` goes whole before CLIPPED, then CLIPPED.
        assert_eq!(c.fit(w("stopped · CLIPPED") - 1.0, font), "CLIPPED");
        assert_eq!(c.fit(w("CLIPPED"), font), "CLIPPED");
        assert_eq!(c.fit(w("CLIPPED") - 1.0, font), "");
        assert_eq!(c.fit(0.0, font), "");
        for room in (0..400).step_by(7) {
            let s = c.fit(room as f32, font);
            assert!(w(&s) <= room as f32, "{room}: {s}");
            // Never a tag cut: what is left of them is whole tags in their order.
            assert!(
                ["", "CLIPPED"].contains(&s.as_str()) || s.ends_with("stopped · CLIPPED"),
                "{room}: {s}"
            );
        }
        // STALE outranks the IR's origin even listed after it.
        let ir = Caption {
            inputs: String::new(),
            details: Vec::new(),
            tags: vec![
                "t = 0 at inserted delay 12.50 ms".into(),
                "STALE 3.2 s".into(),
            ],
        };
        assert_eq!(ir.fit(w("STALE 3.2 s") + 1.0, font), "STALE 3.2 s");
        // Without tags a narrow pane drops the caption altogether rather than an ellipsis.
        let plain = Caption::of_inputs("Room mic");
        assert_eq!(plain.fit(w("Room mic"), font), "Room mic");
        assert_eq!(plain.fit(0.0, font), "");
    }
}
