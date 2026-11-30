//! A plot's caption: the one line saying what the plot shows, the same in every pane. It
//! names the measurement's inputs by their names first (which channels feed the curves is
//! what a plot is most often misread by), then only what changes how the plot reads (a
//! window, a span, a stopped or stale curve). It sits on the plot's top line at the right,
//! where the unit or the plot's title leaves room at the left, in the dim small text.

use crate::canvas::{anchor, cut_to, label, text_width};
use crate::primitives::{HAlign, Layer, Rect, VAlign};
use crate::theme::Theme;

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

/// A caption from its longest form to its shortest when the pane's own `forms` drop their
/// parts for a narrow pane: each led by the `inputs`, which go last, then nothing.
pub fn with_inputs(inputs: &str, forms: &[String]) -> Vec<String> {
    let mut v: Vec<String> = forms.iter().map(|f| line(&[inputs, f])).collect();
    v.push(inputs.to_owned());
    v.push(String::new());
    v.dedup();
    v
}

/// Where a caption's text starts below the plot's top edge.
const TOP: f32 = 4.0;

/// Draws `text` on the caption's place in `plot`, cut to end clear of `left` (where the
/// unit or the title on the same line ends), on `layer`. The text as drawn.
pub(crate) fn draw(layer: &mut Layer, text: &str, plot: Rect, left: f32, theme: &Theme) -> String {
    let font = theme.small_font_size;
    let room = (plot.right() - 6.0 - (left + 12.0)).max(0.0);
    let shown = if text_width(text, font) <= room {
        text.to_owned()
    } else {
        cut_to(text, room, font)
    };
    if !shown.is_empty() {
        layer.labels.push(label(
            shown.clone(),
            [plot.right() - 6.0, plot.y + TOP],
            anchor(HAlign::Right, VAlign::Top),
            font,
            theme.text_dim,
        ));
    }
    shown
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
        assert_eq!(
            with_inputs("Room mic", &["Hann window · cal".into(), "cal".into()]),
            [
                "Room mic · Hann window · cal",
                "Room mic · cal",
                "Room mic",
                ""
            ]
        );
        assert_eq!(with_inputs("", &["cal".into()]), ["cal", ""]);
    }

    #[test]
    fn a_caption_is_cut_to_the_room_beside_the_unit() {
        let theme = Theme::dark();
        let plot = Rect::new(0.0, 0.0, 300.0, 200.0);
        let mut layer = Layer::default();
        let long = "Loop return → Room mic · a very long note that cannot fit beside the unit";
        let shown = draw(&mut layer, long, plot, 120.0, &theme);
        assert!(text_width(&shown, theme.small_font_size) <= 300.0 - 6.0 - 132.0);
        let l = &layer.labels[0];
        assert_eq!((l.pos, l.color), ([294.0, 4.0], theme.text_dim));
    }
}
