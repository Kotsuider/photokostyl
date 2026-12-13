//! Retouching from a visible composite, with one masked layer per edit.

use photocraft_color::SampleType;
use photocraft_doc::{DocId, Document, Layer, LayerId, LayerMask};
use photocraft_geom::Rect;
use photocraft_raster::{Surface, from_rgba_into};
use serde_json::{Value, json};

use crate::{EngineError, Result, Session, jobs};

#[cfg(not(target_arch = "wasm32"))]
mod lama;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub(crate) doc: DocId,
    canvas: Rect,
    area: Rect,
    mask: Surface,
}

fn fail(message: &str) -> EngineError {
    EngineError::Other(message.to_owned())
}

fn document(s: &Session) -> Result<&Document> {
    Ok(&s.active().ok_or(EngineError::NoDocument)?.doc)
}

fn selection(doc: &Document) -> Result<(Rect, &Surface)> {
    if doc.pixel_format().sample != SampleType::U8 {
        return Err(fail("Retouching requires an 8-bit document."));
    }
    let mask = doc.selection.as_ref().ok_or_else(|| fail("Select an area on the canvas first."))?;
    let canvas = doc.bounds();
    let area = if mask.default_pixel()[0] > 0.0 { canvas } else { mask.content_bounds().intersect(&canvas) };
    if area.is_empty() {
        return Err(fail("Select an area on the canvas first."));
    }
    Ok((area, mask))
}

fn pixel_budget(area: Rect) -> Result<()> {
    const MAX_PIXELS: i64 = 32 * 1024 * 1024;
    if i64::from(area.width()) * i64::from(area.height()) > MAX_PIXELS {
        return Err(fail("This area is too large for one retouch operation. Select a smaller region."));
    }
    Ok(())
}

pub(super) fn can_capture(s: &Session) -> Result<()> {
    selection(document(s)?).map(|_| ())
}

pub(super) fn capture(s: &mut Session, _: &Value) -> Result<Value> {
    let doc = document(s)?;
    let (area, mask) = selection(doc)?;
    pixel_budget(area)?;
    s.edit_state.retouch_target = Some(Target { doc: doc.id, canvas: doc.bounds(), area, mask: mask.clone() });
    Ok(json!({"width": area.width(), "height": area.height()}))
}

fn sample(s: &Session) -> Result<(Rect, Target)> {
    let doc = document(s)?;
    let target = s.edit_state.retouch_target.as_ref().ok_or_else(|| fail("Capture the fill area first."))?;
    if target.doc != doc.id || target.canvas != doc.bounds() {
        return Err(fail("Capture the fill area in this document at its current canvas size."));
    }
    let (area, _) = selection(doc)?;
    if area == target.area {
        return Err(fail("Select a separate rectangular sample after capturing the fill area."));
    }
    Ok((area, target.clone()))
}

/// The toolbar uses one entry for the two steps; the Edit menu can recapture explicitly.
pub(super) fn can_sample_fill(s: &Session) -> Result<()> {
    if has_captured_area(s) { can_fill(s) } else { can_capture(s) }
}

pub(super) fn sample_fill(s: &mut Session, params: &Value) -> Result<Value> {
    if has_captured_area(s) {
        fill(s, params)
    } else {
        capture(s, params).map(|mut result| {
            result["captured"] = json!(true);
            result
        })
    }
}

fn has_captured_area(s: &Session) -> bool {
    s.edit_state
        .retouch_target
        .as_ref()
        .is_some_and(|target| s.active().is_some_and(|active| target.doc == active.doc.id && target.canvas == active.doc.bounds()))
}

pub(super) fn can_fill(s: &Session) -> Result<()> {
    sample(s).map(|_| ())
}

pub(super) fn fill(s: &mut Session, _: &Value) -> Result<Value> {
    let (source, target) = sample(s)?;
    pixel_budget(source)?;
    let label = "Fill with Sample";
    let captured = target.clone();
    jobs::edit_job_then(
        s,
        label,
        move |doc, active, ctx| {
            let (_, mask) = selection(doc)?;
            for y in source.y0..source.y1 {
                ctx.check()?;
                for x in source.x0..source.x1 {
                    if mask.sample_channel(x, y, 0) != 1.0 {
                        return Err(fail("Select a solid rectangular sample with no feathering."));
                    }
                }
            }
            let tile = photocraft_compose::render(doc, source);
            apply_layer(doc, active, label, target.area, &target.mask, ctx, |x, y| {
                tile.get(source.x0 + (x - target.area.x0) % (source.x1 - source.x0), source.y0 + (y - target.area.y0) % (source.y1 - source.y0))
            })
        },
        move |s, id| {
            if s.edit_state.retouch_target.as_ref() == Some(&captured) {
                s.edit_state.retouch_target = None;
            }
            Ok(json!({"layer": id.0}))
        },
    )
}

fn apply_layer(
    doc: &mut Document,
    active: &mut Option<LayerId>,
    label: &str,
    area: Rect,
    coverage: &Surface,
    ctx: &jobs::JobCtx,
    pixel: impl Fn(i32, i32) -> [f32; 4],
) -> Result<LayerId> {
    let format = doc.pixel_format();
    let mut layer = Layer::raster(doc.next_layer_name(label), format);
    let mut mask = LayerMask::hide_all();
    let surface = layer.surface_mut().ok_or_else(|| fail("Cannot allocate the retouch layer."))?;
    let mut row = Vec::new();
    let mut mask_row = Vec::new();
    for y in area.y0..area.y1 {
        ctx.check()?;
        row.clear();
        mask_row.clear();
        for x in area.x0..area.x1 {
            let weight = coverage.sample_channel(x, y, 0);
            let mut converted = [0.0; 8];
            let channels = from_rgba_into(&format, if weight > 0.0 { pixel(x, y) } else { [0.0; 4] }, &mut converted);
            row.extend_from_slice(&converted[..channels]);
            mask_row.push(weight);
        }
        let scanline = Rect::new(area.x0, y, area.x1, y + 1);
        surface.write_region(scanline, &row);
        mask.surface.write_region(scanline, &mask_row);
    }
    layer.mask = Some(mask);
    let id = doc.insert_above(None, layer);
    *active = Some(id);
    Ok(id)
}

pub(super) fn lama_available(_: &Session) -> Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    return lama::home().map(|_| ());
    #[cfg(target_arch = "wasm32")]
    Err(fail("LaMa is available in the desktop build."))
}

pub(super) fn can_remove(s: &Session) -> Result<()> {
    can_capture(s)?;
    lama_available(s)
}

pub(super) fn remove(s: &mut Session, _: &Value) -> Result<Value> {
    can_remove(s)?;
    #[cfg(not(target_arch = "wasm32"))]
    return jobs::edit_job(
        s,
        "Remove with LaMa",
        |doc, active, ctx| {
            let (selected, mask) = selection(doc)?;
            let margin = (selected.width().max(selected.height()) / 2).clamp(64, 256);
            let area = selected.inflate(margin as i32).intersect(&doc.bounds());
            pixel_budget(area)?;
            let mask = mask.clone();
            ctx.progress(0.05, "Rendering visible layers");
            let composite = photocraft_compose::render(doc, area).to_rgba8();
            let mut coverage = Vec::with_capacity(composite.pixels.len() / 4);
            let mut rgb = Vec::with_capacity(composite.pixels.len() / 4 * 3);
            for (index, p) in composite.pixels.as_chunks::<4>().0.iter().enumerate() {
                let x = area.x0 + (index % area.width() as usize) as i32;
                let y = area.y0 + (index / area.width() as usize) as i32;
                let weight = (mask.sample_channel(x, y, 0) * 255.0).round() as u8;
                if weight != 0 && p[3] != 255 {
                    return Err(fail("All selected pixels must be opaque for LaMa."));
                }
                coverage.push(weight);
                rgb.extend_from_slice(&p[..3]);
            }
            if !coverage.iter().any(|&v| v >= 127) {
                return Err(fail("LaMa needs a selection with pixels at least half selected."));
            }
            ctx.progress(0.2, "Running LaMa");
            let result = lama::infer(area, &rgb, &coverage, ctx)?;
            ctx.progress(0.9, "Creating masked retouch layer");
            apply_layer(doc, active, "Remove with LaMa", area, &mask, ctx, |x, y| {
                let index = ((y - area.y0) as usize * area.width() as usize + (x - area.x0) as usize) * 3;
                [f32::from(result[index]) / 255.0, f32::from(result[index + 1]) / 255.0, f32::from(result[index + 2]) / 255.0, 1.0]
            })
        },
        |id| json!({"layer": id.0}),
    );
    #[cfg(target_arch = "wasm32")]
    Err(fail("LaMa is available in the desktop build."))
}

pub(super) fn load(s: &mut Session, _: &Value) -> Result<Value> {
    lama_available(s)?;
    #[cfg(not(target_arch = "wasm32"))]
    return jobs::run(s, "Load LaMa Model", false, lama::load, |_, device| Ok(json!({"device": device})));
    #[cfg(target_arch = "wasm32")]
    Err(fail("LaMa is available in the desktop build."))
}

pub(super) fn unload(_: &mut Session, _: &Value) -> Result<Value> {
    #[cfg(not(target_arch = "wasm32"))]
    return lama::unload().map(|unloaded| json!({"unloaded": unloaded}));
    #[cfg(target_arch = "wasm32")]
    Err(fail("LaMa is available in the desktop build."))
}

#[cfg(test)]
mod tests;
