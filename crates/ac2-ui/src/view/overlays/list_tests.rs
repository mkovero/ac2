use super::*;
use crate::forms::{FieldId, Form};
use ac2_proto::units::Dbfs;

/// The names an output's list shows without scrolling, as drawn.
fn seen(l: &crate::forms::ChannelList) -> Vec<String> {
    let ctx = egui::Context::default();
    crate::app::install_fonts(&ctx);
    let ch = crate::theme::chrome(&ac2_scene::theme::Theme::dark());
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let at = egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(170.0, 20.0));
    let mut shapes = Vec::new();
    // Areas are laid out on their first pass and drawn from the next; the cursor's line
    // is scrolled to over the passes after.
    for _ in 0..30 {
        let mut out = ctx.run_ui(input(), |ui| {
            channel_list(ui.ctx(), &ch, l, at, &std::collections::BTreeMap::new());
        });
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if s.clip_rect.contains_rect(t.visual_bounding_rect()) => {
                Some(t.galley.text().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// Eight outputs with five used last: every output is on screen as the list opens.
#[test]
fn every_output_is_in_sight_as_its_list_opens() {
    let outs: Vec<(u16, String)> = (0..8).map(|c| (c, format!("out {}", c + 1))).collect();
    let ins: Vec<(u16, String)> = (0..2).map(|c| (c, format!("In {}", c + 1))).collect();
    let mut f = Form::sweep(None, 0, &ins, &outs, &[], Some(Dbfs(-50.0)));
    let i = f
        .fields
        .iter()
        .position(|x| x.id == FieldId::Output)
        .expect("row");
    f.open_list(i, &[0, 1, 2, 3, 4]);
    let l = f.list.clone().expect("list");
    assert_eq!(l.rows.len(), 8 + 5);
    let names = seen(&l);
    for (_, name) in &outs {
        assert!(names.contains(name), "{name} is out of sight: {names:?}");
    }
    assert_eq!(names.first().map(String::as_str), Some("all"));
}
