//! Auto Reframe Sequence (`sequence.autoReframe`): a copy of a sequence in another aspect (9:16 for
//! phones by default) with Auto Reframe on each picture clip, so every shot keeps its subject in
//! the new frame. The source sequence does not change.
//!
//! The copy keeps the shorter side of the frame (a 1920 x 1080 sequence becomes 1080 x 1920) and
//! everything the sequence holds: tracks, clips, effects, sound, markers. Motion is rescaled as
//! Sequence Settings' Scale Motion option does ([`filmcraft_edit::frame_size::scale_motion`]), so
//! the old composition sits centred in the new frame and nothing is cropped. Each clip of footage,
//! still or nested sequence on a video track then gets Auto Reframe on the sequence's aspect, which
//! makes the picture cover the frame and picks the part that shows; one it already had is set to
//! follow the sequence. Graphics and adjustment layers get no Auto Reframe. One undo step; the copy
//! opens.

use std::collections::HashSet;

use serde_json::{Value, json};

use filmcraft_project::effect::find_effect;
use filmcraft_project::{ItemId, ItemKind, Param, ParamValue};

use crate::commands::{CommandSpec, bad, has_seq, item_p, str_p};
use crate::{EngineError, Result, Session};

const CMD: &str = "sequence.autoReframe";

/// Target aspects: the `aspect` parameter, width and height of the ratio.
const ASPECTS: &[(&str, u32, u32)] = &[("9:16", 9, 16), ("1:1", 1, 1), ("4:5", 4, 5), ("16:9", 16, 9)];
/// Auto Reframe's Motion Preset choices, by the `motion` parameter.
const MOTION: &[&str] = &["slower", "default", "faster"];

/// The frame of aspect `rw:rh` that keeps the shorter side of `w` x `h`, in even pixels.
fn frame_size(w: u32, h: u32, rw: u32, rh: u32) -> (u32, u32) {
    let short = w.min(h).max(2) as f64;
    let r = rw as f64 / rh.max(1) as f64;
    let (fw, fh) = if r <= 1.0 { (short, short / r) } else { (short * r, short) };
    let even = |x: f64| ((x / 2.0).round() * 2.0).clamp(2.0, 16_384.0) as u32;
    (even(fw), even(fh))
}

fn auto_reframe_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    let src = match p.get("sequence") {
        None | Some(Value::Null) => s.state.active_sequence.ok_or(EngineError::NoSequence)?,
        Some(_) => item_p(p, "sequence").ok_or_else(|| bad(CMD, "`sequence` must be a sequence id"))?,
    };
    let seq = s.project.sequence(src).ok_or_else(|| bad(CMD, format!("item {} is not a sequence", src.0)))?;
    let aspect = str_p(p, "aspect").unwrap_or("9:16");
    let &(label, rw, rh) = ASPECTS.iter().find(|a| a.0 == aspect).ok_or_else(|| bad(CMD, "`aspect` must be 9:16, 1:1, 4:5 or 16:9"))?;
    let motion = str_p(p, "motion").unwrap_or("default");
    let preset = MOTION.iter().position(|m| *m == motion).ok_or_else(|| bad(CMD, "`motion` must be slower, default or faster"))? as u32;
    let (w, h) = frame_size(seq.settings.width, seq.settings.height, rw, rh);
    // the clips that show a picture of their own: footage, stills, subclips and nests
    let pictures: HashSet<ItemId> = seq
        .video_tracks
        .iter()
        .flat_map(|t| t.items.iter().map(|i| i.item))
        .filter(|id| s.project.item(*id).is_some_and(|pi| matches!(pi.kind, ItemKind::Media(_) | ItemKind::Sequence(_) | ItemKind::Subclip { .. })))
        .collect();
    let base = s.project.item(src).map(|i| i.name.clone()).unwrap_or_default();
    let name = match str_p(p, "name") {
        Some(n) if !n.trim().is_empty() => n.to_string(),
        Some(_) => return Err(bad(CMD, "`name` must not be empty")),
        None => format!("{base} ({label})"),
    };
    let effect = find_effect("auto_reframe").ok_or_else(|| EngineError::Other("the Auto Reframe effect is missing".into()))?;
    let (id, reframed) = s.edit("Auto Reframe Sequence", |pr, st| {
        let copy = pr.duplicate_item(src).ok_or(EngineError::NoSequence)?;
        copy.name = name.clone();
        // in Freeform view the copy gets a card of its own
        copy.metadata.retain(|k, _| !crate::project_panel::is_freeform_key(k));
        let id = copy.id;
        let q = pr.sequence_mut(id).ok_or(EngineError::NoSequence)?;
        let old_size = (q.settings.width, q.settings.height);
        q.settings.width = w;
        q.settings.height = h;
        q.settings.validate().map_err(|e| bad(CMD, e))?;
        // Position is in sequence pixels: without this, what sat in the middle of the old frame
        // would sit off-centre in the new one
        filmcraft_edit::frame_size::scale_motion(q, old_size, (w, h));
        let mut reframed = 0usize;
        for it in q.video_tracks.iter_mut().flat_map(|t| t.items.iter_mut()).filter(|it| pictures.contains(&it.item)) {
            let at = match it.effects.iter().position(|e| e.effect == "auto_reframe") {
                Some(k) => k,
                None => {
                    it.effects.push(effect.instance());
                    it.effects.len() - 1
                }
            };
            if let Some(e) = it.effects.get_mut(at) {
                e.enabled = true;
                e.params.insert("aspect".into(), Param::new(ParamValue::Choice(0)));
                e.params.insert("preset".into(), Param::new(ParamValue::Choice(preset)));
            }
            reframed += 1;
        }
        st.active_sequence = Some(id);
        if !st.open_sequences.contains(&id) {
            st.open_sequences.push(id);
        }
        st.selection.clear();
        Ok((id, reframed))
    })?;
    Ok(json!({"sequence": id.0, "name": name, "width": w, "height": h, "aspect": label, "reframed": reframed}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: CMD,
        label: "Auto Reframe Sequence…",
        menu: &["Sequence"],
        shortcut: None,
        params: r#"{"aspect":"9:16|1:1|4:5|16:9"? (9:16),"motion":"slower|default|faster"? (default),"name":str? (default "<name> (<aspect>)"),"sequence":id? (default the active one)}"#,
        enabled: has_seq,
        run: auto_reframe_sequence,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    }]
}

#[cfg(test)]
mod tests {
    use super::frame_size;

    #[test]
    fn the_new_frame_keeps_the_shorter_side() {
        assert_eq!(frame_size(1920, 1080, 9, 16), (1080, 1920));
        assert_eq!(frame_size(3840, 2160, 1, 1), (2160, 2160));
        assert_eq!(frame_size(1920, 1080, 4, 5), (1080, 1350));
        assert_eq!(frame_size(1080, 1920, 16, 9), (1920, 1080));
        let (w, h) = frame_size(1279, 721, 9, 16);
        assert!(w % 2 == 0 && h % 2 == 0 && h > w, "{w} x {h}");
    }
}
