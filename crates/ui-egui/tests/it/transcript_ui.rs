//! Headless UI test of the Text panel's Transcript tab: the Transcribe button, the word view,
//! clicking words (In/Out from the selection) and extracting the selected text.
//!
//! Set `FILMCRAFT_UI_SNAPSHOT_DIR=<dir>` to also render the window offscreen with wgpu and write
//! `transcript-*.png` there; without it no GPU is needed.

use crate::support::{Drive, Launch, builder, demo_session, driver, save_snapshot, with_snapshots};
use egui_kittest::kittest::Queryable as _;
use serde_json::{Value, json};

driver!(Driver);

impl Driver {
    fn demo() -> Self {
        Self::open(demo_session(), with_snapshots(builder()))
    }
    fn snapshot(&mut self, name: &str) {
        save_snapshot(self, 2, &format!("transcript-{name}.png"));
    }
}

fn show_transcript_with_words(d: &mut Driver) {
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let probe = demo_session();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let words = ["Hello", "world."]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": a.source_in.0 + (i as i64 * filmcraft_time::TICKS_PER_SECOND / 2), "end": a.source_in.0 + (i as i64 * filmcraft_time::TICKS_PER_SECOND / 2) + 1000, "speaker": 0}))
        .collect::<Vec<_>>();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
}

#[test]
fn transcript_tab_selects_and_extracts_words() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.generate"), vec!["text.transcript.generate".to_string()], "empty state offers Transcribe");

    // bring a transcript for the first A1 clip's media (as an agent without a speech model would)
    let probe = demo_session();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words: Vec<Value> = ["Hello", "um", "there", "friend."]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": tk(0.5 + i as f64 * 0.5), "end": tk(0.9 + i as f64 * 0.5), "speaker": 0}))
        .collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
    let export = d
        .ok("ui.elements", json!({"prefix": "text.transcript.export"}))
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == "text.transcript.export"))
        .cloned()
        .expect("Export Transcript toolbar button");
    assert_ne!(export["label"], "transcript.export", "the toolbar uses the command title");
    // Every toolbar button is named by its command's title, never by its id (a command left out of the catalogue
    // shows its id).
    let toolbar = d.ok("ui.elements", json!({"prefix": "text.transcript."}));
    let unnamed: Vec<&Value> = toolbar
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["label"].as_str().is_some_and(|l| l.starts_with("transcript.") || l.starts_with("textPanel.")))
        .collect();
    assert!(unnamed.is_empty(), "toolbar buttons without a name: {unnamed:?}");
    assert!(export["rect"][2].as_f64().is_some_and(|width| width < 60.0), "the command renders as an icon-sized button: {export}");
    let ids = d.ids("text.transcript.word.");
    assert_eq!(ids.len(), 4, "{ids:?}");
    d.snapshot("words");

    d.ok("ui.click", json!({"id": "text.transcript.word.1"}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "text.transcript.extract"}));
    d.frames(3);
    let r = d.ok("engine.execute", json!({"command": "transcript.inspect", "params": {}}));
    let left: Vec<&str> = r["words"].as_array().unwrap().iter().filter_map(|w| w["text"].as_str()).collect();
    assert_eq!(left, ["Hello", "there", "friend."]);
    assert_eq!(d.ids("text.transcript.word.").len(), 3);
}

/// F2 on selected words opens Correct Text… with them; what is typed there replaces them in the transcript, the
/// corrected words stay selected, and the video keeps its length.
#[test]
fn f2_corrects_the_selected_words() {
    let mut d = Driver::demo();
    show_transcript_with_words(&mut d);
    let length = d.app().session.active_sequence().unwrap().duration();
    d.ok("ui.click", json!({"id": "text.transcript.word.1"}));
    d.frames(3);
    d.ok("ui.key", json!({"key": "F2"}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.correction.text"), vec!["text.transcript.correction.text".to_string()], "F2 opens the form");
    d.ok("ui.click", json!({"id": "text.transcript.correction.text"}));
    d.ok("ui.key", json!({"key": "Cmd+A"}));
    d.ok("ui.type", json!({"text": "le monde."}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.transcript.correction.ok"}));
    d.frames(3);
    let r = d.ok("engine.execute", json!({"command": "transcript.inspect", "params": {}}));
    let words: Vec<&str> = r["words"].as_array().unwrap().iter().filter_map(|w| w["text"].as_str()).collect();
    assert_eq!(words, ["Hello", "le", "monde."]);
    assert_eq!(d.app().ui.transcript_sel, Some((1, 2)), "the corrected words are selected");
    assert_eq!(d.app().session.active_sequence().unwrap().duration(), length, "the video is not cut");

    // the strip's pencil opens it too, on the words now selected
    d.ok("ui.click", json!({"id": "text.transcript.correct"}));
    d.frames(3);
    assert_eq!(d.ids("text.transcript.correction.text").len(), 1, "the pencil opens the form");
    d.ok("ui.click", json!({"id": "text.transcript.correction.cancel"}));
    d.frames(3);
    assert!(d.ids("text.transcript.correction.text").is_empty(), "Cancel closes it");
}

/// The Transcript toolbar's Remove Pauses action applies the same edit as the engine command.
#[test]
fn transcript_toolbar_removes_pauses() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let probe = demo_session();
    let item = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| item.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words = json!([
        {"text": "Hello", "start": tk(0.5), "end": tk(0.9)},
        {"text": "there.", "start": tk(3.0), "end": tk(3.4)}
    ]);
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": item.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
    let gap = |d: &mut Driver| {
        let r = d.ok("engine.execute", json!({"command": "transcript.inspect", "params": {}}));
        let words = r["words"].as_array().unwrap();
        words[1]["start"].as_f64().unwrap() - words[0]["end"].as_f64().unwrap()
    };
    let before = gap(&mut d);
    assert!(before > 2.0, "the fixture starts with a long gap: {before}");
    assert!(d.ids("text.transcript.removePauses").iter().any(|id| id == "text.transcript.removePauses"), "the toolbar offers Remove Pauses");
    let _ = d.harness.get_by_role_and_label(egui::accesskit::Role::Button, "Remove Pauses");
    d.ok("ui.click", json!({"id": "text.transcript.removePauses"}));
    d.frames(3);
    let after = gap(&mut d);
    assert!(after < before / 2.0, "the pause was removed: {before} -> {after}");
}

/// #5614: Remove Pauses and Create captions both remain available in a narrow Text panel.
#[test]
fn transcript_toolbar_keeps_captions_and_remove_pauses_in_a_narrow_panel() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let probe = demo_session();
    let item = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| item.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words = json!([
        {"text": "Hello", "start": tk(0.5), "end": tk(0.9)},
        {"text": "there.", "start": tk(3.0), "end": tk(3.4)}
    ]);
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": item.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
    d.harness.set_size(egui::vec2(737.0, 980.0));
    d.frames(3);
    let panel = d.expect_rect("panel.Text");
    assert!((panel[2] - 230.0).abs() < 1.0, "the test uses a 230 pt Text panel: {panel:?}");
    let ids = d.ids("text.transcript.");
    assert!(ids.iter().any(|id| id == "text.transcript.removePauses"), "Remove Pauses must remain reachable at 230 pt: {ids:?}");
    assert!(ids.iter().any(|id| id == "text.transcript.createCaptions"), "Create captions must remain reachable at 230 pt: {ids:?}");
}

/// A transcript selection belongs to its sequence: showing another sequence drops it, so Extract and Lift never take
/// the other sequence's words at the same indices.
#[test]
fn another_sequence_drops_the_transcript_selection() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let probe = demo_session();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let words: Vec<Value> = ["One", "two", "three", "four", "five", "six", "seven"]
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"text": w, "start": tk(0.5 + i as f64 * 0.5), "end": tk(0.9 + i as f64 * 0.5), "speaker": 0}))
        .collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(3);
    d.ok("ui.click", json!({"id": "text.transcript.word.1"}));
    d.frames(3);
    assert!(d.app().ui.transcript_sel.is_some(), "a word is selected");
    // a second sequence of the same clip: its transcript has as many words
    d.ok("engine.execute", json!({"command": "file.newSequenceFromClip", "params": {"items": [a.item.0]}}));
    d.frames(3);
    assert!(d.app().ui.transcript_sel.is_none(), "the other sequence starts with no selection");
}

/// #2402: when speech-to-text is unavailable, Transcribe is disabled.
#[test]
fn transcribe_is_disabled_without_speech_to_text() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics", "speechAvailable": false}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let els = d.ok("ui.elements", json!({"prefix": "text.transcript.generate"}));
    let button = els.as_array().unwrap().iter().find(|e| e["id"] == "text.transcript.generate").expect("the Transcribe button").clone();
    assert_eq!(button["enabled"], json!(false), "{button}");
}

/// A long transcript runs only the paragraphs in view: out-of-view paragraphs keep their size and add no nodes, and
/// scrolling to the end brings the last paragraph in.
#[test]
fn long_transcript_runs_only_the_paragraphs_in_view() {
    let mut d = Driver::demo();
    d.ok("ui.set", json!({"workspace": "Captions and Graphics"}));
    d.frames(2);
    d.ok("ui.click", json!({"id": "text.tab.Transcript"}));
    d.frames(3);
    let probe = demo_session();
    let a = probe.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let tk = |s: f64| a.source_in.0 + (s * filmcraft_time::TICKS_PER_SECOND as f64) as i64;
    let paragraphs = 60usize;
    let words: Vec<Value> = (0..paragraphs * 3)
        .map(|i| json!({"text": format!("w{i}"), "start": tk(0.5 + i as f64 * 0.02), "end": tk(0.51 + i as f64 * 0.02), "speaker": (i / 3) % 2}))
        .collect();
    d.ok("engine.execute", json!({"command": "transcript.set", "params": {"item": a.item.0, "transcript": {"language": "en", "words": words}}}));
    d.frames(4);
    let headings = |d: &mut Driver| d.ids("text.transcript.paragraph.").into_iter().filter(|id| id.ends_with(".heading")).collect::<Vec<_>>();
    let shown = headings(&mut d);
    assert!(!shown.is_empty(), "the first paragraphs are in view");
    assert!(shown.len() < paragraphs / 2, "a long transcript runs far fewer paragraphs than it has: {} of {paragraphs}", shown.len());
    let last = format!("text.transcript.paragraph.{}.heading", paragraphs - 1);
    assert!(!shown.contains(&last), "the last paragraph is out of view");

    let first = d.ok("ui.elements", json!({"prefix": "text.transcript.paragraph.0.heading"}));
    let rect = first[0]["rect"].as_array().expect("the first heading has a rect").iter().filter_map(Value::as_f64).collect::<Vec<_>>();
    for _ in 0..40 {
        d.ok("ui.scroll", json!({"x": rect[0] + rect[2] / 2.0, "y": rect[1] + rect[3] / 2.0, "dy": -2000.0}));
        d.frames(3);
        if headings(&mut d).contains(&last) {
            break;
        }
    }
    assert!(headings(&mut d).contains(&last), "scrolling to the end brings the last paragraph in");
}

/// An agent's `engine.execute` without a `path` gets the engine's error; the menu opens the dialog.
#[test]
fn transcript_export_without_a_path_errors_for_agents_and_opens_the_dialog_from_the_menu() {
    let mut d = Driver::demo();
    show_transcript_with_words(&mut d);
    let v = d.call("engine.execute", json!({"command": "transcript.export", "params": {}}));
    assert_eq!(v["ok"], json!(false), "{v}");
    assert!(d.ids("transcriptExport.ok").is_empty(), "no dialog for an agent call");
    let opened = d.ok("ui.menu.invoke", json!({"id": "transcript.export", "params": {}}));
    assert_eq!(opened["dialog"], "transcriptExport", "the menu command opens the export dialog: {opened}");
}
