use photocraft_color::{ColorMode, PixelFormat, SampleType};
use photocraft_geom::Size;

use super::*;

fn choose(doc: &mut Document, area: Rect) {
    let mut selection = Surface::new(PixelFormat::GRAY8);
    selection.write_region(area, &vec![1.0; (area.width() * area.height()) as usize]);
    doc.selection = Some(selection);
}

#[test]
fn repeated_sample_keeps_rgba_and_uses_one_masked_history_step() {
    let target = Rect::new(0, 1, 5, 2);
    let sample = Rect::new(0, 0, 2, 1);
    let mut s = crate::session();
    let mut doc = Document::new("Sample", Size::new(6, 3), ColorMode::Rgb, SampleType::U8);
    let mut source = Layer::raster("Two pixels", PixelFormat::RGBA8);
    let colors = [1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 128.0 / 255.0];
    source.surface_mut().unwrap().write_region(sample, &colors);
    doc.insert_above(None, source);
    choose(&mut doc, target);
    s.add_document(doc, None);

    s.execute("edit.captureSampleFillArea", json!({})).unwrap();
    s.edit("Sample selection", |doc, _| {
        choose(doc, sample);
        Ok(())
    })
    .unwrap();
    let before = s.active().unwrap().history.past_len();
    let output = s.execute("edit.fillWithSample", json!({})).unwrap();
    let result_id = LayerId(output["layer"].as_u64().unwrap());
    let after = s.active().unwrap();
    let layer = after.doc.layer(result_id).unwrap();
    let row = layer.surface().unwrap().read_region(target);
    assert_eq!(&row[..8], &colors);
    assert_eq!(&row[8..16], &colors);
    assert_eq!(&row[16..], &colors[..4]);
    assert_eq!(layer.mask.as_ref().unwrap().value(4, 1), 1.0);
    assert_eq!(layer.mask.as_ref().unwrap().value(5, 1), 0.0);
    assert_eq!(after.history.past_len(), before + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.active().unwrap().doc.layer(result_id).is_none());
}
