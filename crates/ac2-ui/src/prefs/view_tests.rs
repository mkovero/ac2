//! A pane's views and display switches in `ui.toml`.

use super::tests::two_panes;
use super::*;

/// The min/max switch is kept with its pane, written only when on.
#[test]
fn the_min_max_switch_round_trips() {
    let mut p = UiPrefs::default();
    p.layout.panes = Some(two_panes());
    assert!(!p.to_toml().contains("min_max"));
    let mut panes = two_panes();
    panes.views[1].modes.min_max = true;
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    assert!(text.contains("min_max = true"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
}

/// A view name this build has no view of (hand-edited, or a view no longer offered: an
/// `ir` without its display, `response` for the transfer stack, the spectrum over its
/// spectrograph) costs its pane that view alone: the kind's default, every other setting
/// of the pane and every other pane kept.
#[test]
fn an_unknown_view_falls_back_in_its_pane_alone() {
    for (field, name, kind) in [
        ("spl_view", "bars", "spl"),
        ("transfer_view", "ir", "transfer"),
        ("transfer_view", "response", "transfer"),
        ("sweep_view", "ir", "distortion"),
        ("spectrum_view", "spectrum_spectrograph", "spectrum"),
        ("programme_view", "vectorscope", "programme"),
    ] {
        let text = format!(
            "spl_hold_ms = 250\n[layout]\nfocus = 2\n\n[layout.tree]\nsplit = \"row\"\nratio = 0.5\n\
             a = {{ pane = 1 }}\nb = {{ pane = 2 }}\n\n[[layout.panes]]\nid = 1\nkind = \"{kind}\"\n\
             {field} = \"{name}\"\nchrome = \"no_grid\"\n\n[[layout.panes]]\nid = 2\n\
             kind = \"transfer\"\ntransfer_view = \"phase\"\n"
        );
        let q = UiPrefs::from_toml(&text).expect(&text);
        assert_eq!(q.spl_hold_ms, Some(250));
        let panes = q.layout.panes.clone().expect("the layout is kept");
        assert_eq!(panes.focus, PaneId(2));
        let pane = |id| {
            panes
                .views
                .iter()
                .find(|v| v.id == PaneId(id))
                .expect("pane")
        };
        let one = pane(1);
        let want = PaneModes {
            chrome: PlotChrome::NoGrid,
            ..PaneModes::default()
        };
        assert_eq!(one.modes, want, "{field} = {name}");
        assert_eq!(pane(2).modes.transfer, TransferView::Phase);
        // Written back as the view the pane now shows.
        let line = format!("{field} = \"{name}\"");
        assert!(!q.to_toml().contains(&line), "{line}");
    }
}

/// Each pane keeps its own views, written by name; a pane written without them takes
/// the defaults (the meter with the Leq windows, the spectrum).
#[test]
fn pane_views_default_and_keep_a_choice() {
    assert_eq!(PaneModes::default().spl, SplMode::MeterLeq);
    assert_eq!(PaneModes::default().spectrum, SpectrumMode::Spectrum);
    let q = UiPrefs::from_toml(
        "[layout]\n\n[layout.tree]\npane = 1\n\n[[layout.panes]]\nid = 1\nkind = \"spl\"\n",
    )
    .expect("parse");
    let v = &q.layout.panes.expect("tree").views[0];
    assert_eq!((v.kind, v.modes), (PaneKind::Spl, PaneModes::default()));
    for (spl, name) in [
        (SplMode::Meter, "meter"),
        (SplMode::Leq, "leq"),
        (SplMode::MeterLeq, "meter_leq"),
        (SplMode::Bands, "bands"),
    ] {
        let mut p = UiPrefs::default();
        let mut panes = two_panes();
        panes.views[1].modes.spl = spl;
        p.layout.panes = Some(panes);
        let text = p.to_toml();
        assert!(text.contains(&format!("spl_view = \"{name}\"")), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    }
    for (mode, name) in [
        (SpectrumMode::Spectrum, "spectrum"),
        (SpectrumMode::Spectrograph, "spectrograph"),
    ] {
        let mut p = UiPrefs::default();
        let mut panes = two_panes();
        panes.views[0].kind = PaneKind::Spectrum;
        panes.views[0].modes.spectrum = mode;
        p.layout.panes = Some(panes);
        let text = p.to_toml();
        assert!(
            text.contains(&format!("spectrum_view = \"{name}\"")),
            "{text}"
        );
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    }
    // Every view of the transfer and sweep chains, the IR's displays among them.
    let names = [
        "magnitude",
        "phase",
        "coherence",
        "alignment",
        "ir_linear",
        "ir_log",
        "etc",
    ];
    for (view, name) in TransferView::ALL.into_iter().zip(names) {
        let mut p = UiPrefs::default();
        let mut panes = two_panes();
        panes.views[0].modes.transfer = view;
        p.layout.panes = Some(panes);
        let text = p.to_toml();
        assert!(
            text.contains(&format!("transfer_view = \"{name}\"")),
            "{text}"
        );
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    }
    let names = ["response", "ir_linear", "ir_log", "etc", "room"];
    for (mode, name) in SweepMode::ALL.into_iter().zip(names) {
        let mut p = UiPrefs::default();
        let mut panes = two_panes();
        panes.views[0].kind = PaneKind::Distortion;
        panes.views[0].modes.sweep = mode;
        p.layout.panes = Some(panes);
        let text = p.to_toml();
        assert!(text.contains(&format!("sweep_view = \"{name}\"")), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    }
}
