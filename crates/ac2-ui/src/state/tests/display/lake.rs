//! The 3D spectrograph's lake mirror: a spectrum compared into the pane's measurement (C)
//! hangs below the floor; without one the view draws its measurement alone.

use super::follow::{Clock, sp};
use super::*;
use crate::state::{Pick, With};
use ac2_proto::model::layout::EntryRef;

/// What the pane's 3D view draws: whether its skyline carries a mirror, and the legend.
fn drawn_3d(t: &T, p: PaneId, sky: &mut crate::scenes::PaneSkylines) -> (bool, Vec<String>) {
    let s = crate::scenes::spectrograph_3d(
        &t.st,
        p,
        sky,
        (ac2_scene::primitives::SkylineTier::Full, false),
        (0.0, None),
        &Theme::dark(),
        Viewport::new(800.0, 500.0),
        now(),
    );
    let mirrored = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.skylines)
        .next()
        .expect("a skyline")
        .mirror
        .is_some();
    (mirrored, s.legend_shown)
}

#[test]
fn a_compared_spectrum_hangs_below_the_floor_until_the_compare_is_cleared() {
    let mut t = T::new();
    let mut s = daemon_state();
    s.measurements.push(meas(4, "Sub 2", spectrum()));
    t.conn(mirror(s));
    let p = sp(&t);
    t.drop_meas(p, MeasId(2));
    if let Some(v) = t.st.layout.view_mut(p) {
        v.modes.spectrum = ac2_scene::view::SpectrumMode::Spectrograph3d;
    }
    // The mirrored channel the louder: the level axis must rise for it.
    let both = [(2, -30.0), (4, 0.0)];
    let mut c = Clock::new();
    c.run(&mut t, 2.0, &both);
    let mut sky = crate::scenes::PaneSkylines::default();
    assert_eq!(t.st.lake_mirror(p).map(|m| m.id), None, "nothing compared");
    assert_eq!(drawn_3d(&t, p, &mut sky), (false, vec!["Sub".to_owned()]));
    assert!(sky.mirror.is_none());

    let pick = Pick::here(EntryRef::Group { meas: MeasId(4) });
    t.st.layout.view_mut(p).expect("the pane").with = With::of(&[pick]);
    c.run(&mut t, 5.0, &both);
    assert_eq!(t.st.lake_mirror(p).map(|m| m.id), Some(MeasId(4)));
    assert_eq!(
        drawn_3d(&t, p, &mut sky),
        (
            true,
            vec!["Sub".to_owned(), "Sub 2 · cmp · mirrored".to_owned()]
        )
    );
    assert_eq!(sky.mirror.as_ref().map(|m| m.0), Some(MeasId(4)));
    // The level axis frames both halves: the mirrored one's levels are in its sample, so
    // its peaks do not stand past the ceiling.
    let r = t.st.level_range(p).expect("level axis");
    assert!(r.hi >= 0.0, "{r:?}");

    t.st.layout.view_mut(p).expect("the pane").with = With::of(&[]);
    c.run(&mut t, 0.5, &both);
    assert_eq!(drawn_3d(&t, p, &mut sky), (false, vec!["Sub".to_owned()]));
    assert!(sky.mirror.is_none());
}

/// The legend's corner and show/hide commands act on the 3D view's plate as on every
/// view's, and the palette offers them there.
#[test]
fn the_legend_commands_move_and_hide_the_3d_legend() {
    let mut t = T::new();
    t.conn(mirror(daemon_state()));
    let p = sp(&t);
    t.drop_meas(p, MeasId(2));
    if let Some(v) = t.st.layout.view_mut(p) {
        v.modes.spectrum = ac2_scene::view::SpectrumMode::Spectrograph3d;
    }
    let mut c = Clock::new();
    c.run(&mut t, 2.0, &[(2, -30.0)]);
    t.st.apply(Msg::FocusPane(p), &t.keys);
    assert_eq!(t.st.scope(), crate::keys::Scope::Spectrograph3d);
    let mut sky = crate::scenes::PaneSkylines::default();
    let mut legend = |t: &T| {
        crate::scenes::spectrograph_3d(
            &t.st,
            p,
            &mut sky,
            (ac2_scene::primitives::SkylineTier::Full, false),
            (0.0, None),
            &Theme::dark(),
            Viewport::new(800.0, 500.0),
            now(),
        )
        .legend_box
        .map(|b| (b.plate.area, b.rect))
    };
    let (area, at_rest) = legend(&t).expect("the legend plate");
    let keys = t.keys.clone();
    t.st.apply(Msg::Command(CommandId::LegendBottomRight), &keys);
    let (_, moved) = legend(&t).expect("the legend plate");
    assert_ne!(moved, at_rest);
    // In the bottom-right corner, its inset from the edges.
    let near = |gap: f32| (0.0..=ac2_scene::legend::INSET + 1.0).contains(&gap);
    assert!(
        near(area.x + area.w - (moved.x + moved.w)),
        "{moved:?} in {area:?}"
    );
    assert!(
        near(area.y + area.h - (moved.y + moved.h)),
        "{moved:?} in {area:?}"
    );
    t.st.apply(Msg::Command(CommandId::LegendHide), &keys);
    assert_eq!(legend(&t), None);
    t.st.apply(Msg::Command(CommandId::LegendHide), &keys);
    assert!(legend(&t).is_some());
    let mut pal = crate::palette::Palette::default();
    pal.type_text("legend bottom-right");
    assert_eq!(
        pal.entries(&keys, crate::keys::Scope::Spectrograph3d)
            .first()
            .map(|e| e.command),
        Some(CommandId::LegendBottomRight)
    );
}

/// The two halves draw from their own histories: the spike count's toast reads each, and
/// where they are held back differently names the half. The first channel's spectrum holds
/// 3 – 27 kHz, fewer rows in the pane's span than 4× has columns, so its columns stay 4×'s;
/// the mirror's holds 400 Hz – 20 kHz, more rows than 4×'s columns and fewer than 8×'s, so
/// its columns stop at its rows.
#[test]
fn the_spike_count_names_the_half_a_limit_holds_back() {
    use ac2_scene::spectrograph::{SpectrographFrame, SpectrographHistory};
    use ac2_scene::spectrograph_3d::SpikeCount;
    let mut t = T::new();
    let mut s = daemon_state();
    s.measurements.push(meas(4, "Sub 2", spectrum()));
    t.conn(mirror(s));
    let p = sp(&t);
    t.drop_meas(p, MeasId(2));
    if let Some(v) = t.st.layout.view_mut(p) {
        v.modes.spectrum = ac2_scene::view::SpectrumMode::Spectrograph3d;
    }
    let both = [(2, -30.0), (4, 0.0)];
    let mut c = Clock::new();
    let pick = Pick::here(EntryRef::Group { meas: MeasId(4) });
    t.st.layout.view_mut(p).expect("the pane").with = With::of(&[pick]);
    c.run(&mut t, 2.0, &both);
    t.st.apply(Msg::FocusPane(p), &t.keys);
    assert_eq!(t.st.lake_mirror(p).map(|m| m.id), Some(MeasId(4)));
    t.st.auto_tier = Some(ac2_scene::primitives::SkylineTier::Full);
    let span = t.st.rig.folded.spectrographs[&MeasId(2)].span_s();
    let mut narrow = SpectrographHistory::new(span);
    let edges: Vec<(f64, f64)> = (0..200)
        .map(|i| {
            let f = |i: f64| 400.0 * 50f64.powf(i / 200.0);
            (f(f64::from(i)), f(f64::from(i + 1)))
        })
        .collect();
    let level = vec![-20.0; edges.len()];
    narrow.push(&SpectrographFrame {
        times: &[],
        seq: 1,
        at_ns: 1_000_000_000,
        grid: ac2_proto::GridId(77),
        edges: &edges,
        scale: ac2_proto::model::LevelScale::Dbfs,
        quantity: ac2_scene::spectrum::Quantity::Tone,
        level: &level,
        validity: None,
    });
    t.st.rig.folded.spectrographs.insert(MeasId(4), narrow);
    let at = t.st.spike_at().expect("a 3D view");
    let first = at.first.span_rows.expect("rows");
    let mirror = at
        .mirror
        .and_then(|m| m.span_rows)
        .expect("the mirror's rows");
    assert!(first < 384, "{first}");
    assert!((384..=543).contains(&mirror), "{mirror}");
    t.st.prefs.spike_count = SpikeCount::X8;
    t.key("Shift+K");
    assert_eq!(t.st.prefs.spike_count, SpikeCount::X16);
    assert_eq!(
        t.last_toast(),
        "3D spike count: 16×, more GPU time; first channel: finer in time only, the columns \
         stay 4×'s: the span holds fewer spectrograph rows than that; mirror: finer in time \
         only, the columns are already the spectrograph's own rows"
    );
    // Where both halves are held alike, no half is named.
    t.st.prefs.spike_count = SpikeCount::X8;
    t.st.auto_tier = Some(ac2_scene::primitives::SkylineTier::Lite);
    t.key("Shift+K");
    assert_eq!(
        t.last_toast(),
        "3D spike count: 16×, drawn as 4×: the most lite quality draws"
    );
}
