//! Caption tracks.
//!
//! Premiere keeps captions in their own track area above the video tracks. A [`CaptionTrack`] has a
//! format (Subtitle, CEA-608, CEA-708, Teletext), a track style (font, size, colour, background box,
//! position) and a list of [`Caption`] blocks with exact in/out times in sequence ticks. Captions on
//! one track never overlap (like track items); [`CaptionTrack::check`] verifies it.
//!
//! Caption text is kept as written (lines separated by `\n`, inline `<i>`/`<b>`/`<u>` tags and
//! WebVTT cue settings preserved) so files round-trip; renderers strip markup for display.
//!
//! A caption made from a transcript also knows when each of its words is spoken
//! ([`Caption::words`]), which animated track styles ([`CaptionAnimation`]) follow; any other
//! caption spreads its words over its duration ([`Caption::word_spans`]).

use filmcraft_time::{Tick, TimeRange};
use serde::{Deserialize, Serialize};

use crate::{ClipId, TrackId};

/// Caption stream format of a track (Premiere's "Caption Format" choices).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptionFormat {
    /// Open/sidecar subtitles (SRT, WebVTT).
    #[default]
    Subtitle,
    /// CEA-608 (line 21) closed captions.
    Cea608,
    /// CEA-708 (DTVCC) closed captions.
    Cea708,
    /// EBU Teletext subtitles.
    Teletext,
}

impl CaptionFormat {
    pub const ALL: [CaptionFormat; 4] = [CaptionFormat::Subtitle, CaptionFormat::Cea608, CaptionFormat::Cea708, CaptionFormat::Teletext];
    pub fn label(self) -> &'static str {
        match self {
            CaptionFormat::Subtitle => "Subtitle",
            CaptionFormat::Cea608 => "CEA-608",
            CaptionFormat::Cea708 => "CEA-708",
            CaptionFormat::Teletext => "Teletext",
        }
    }
    pub fn from_name(s: &str) -> Option<CaptionFormat> {
        let n = s.to_ascii_lowercase().replace(['-', ' ', '_'], "");
        Self::ALL.iter().copied().find(|f| f.label().to_ascii_lowercase().replace(['-', ' '], "") == n)
    }
    /// Characters per line limit used when wrapping (608 is fixed at 32 columns).
    pub fn max_columns(self) -> Option<usize> {
        match self {
            CaptionFormat::Cea608 => Some(32),
            CaptionFormat::Teletext => Some(40),
            CaptionFormat::Cea708 => Some(42),
            CaptionFormat::Subtitle => None,
        }
    }
}

/// Horizontal text alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptionAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// Vertical placement of the caption block in the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptionAnchor {
    Top,
    Middle,
    #[default]
    Bottom,
}

/// How a caption track shows the word being spoken ([`Caption::word_spans`]). Burned-in captions
/// only: caption files keep the text and times.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptionAnimation {
    /// The whole caption shows as it is.
    #[default]
    None,
    /// The whole caption shows; the word being spoken takes the highlight colour.
    Highlight,
    /// Words appear as they are spoken; the newest takes the highlight colour.
    WordByWord,
    /// The whole caption shows; the word being spoken takes the highlight colour and grows a little.
    Pop,
}

impl CaptionAnimation {
    pub const ALL: [CaptionAnimation; 4] = [CaptionAnimation::None, CaptionAnimation::Highlight, CaptionAnimation::WordByWord, CaptionAnimation::Pop];
    /// The name commands and files use.
    pub fn id(self) -> &'static str {
        match self {
            CaptionAnimation::None => "none",
            CaptionAnimation::Highlight => "highlight",
            CaptionAnimation::WordByWord => "wordByWord",
            CaptionAnimation::Pop => "pop",
        }
    }
    pub fn from_id(s: &str) -> Option<CaptionAnimation> {
        Self::ALL.iter().copied().find(|a| a.id().eq_ignore_ascii_case(s.trim()))
    }
}

/// Track-level caption style (Premiere's caption track style / Essential Graphics text settings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionStyle {
    /// Font family name (bundled, craft-fonts or system); unknown or empty names fall back to Inter.
    pub font: String,
    /// Font size in pixels for a 1080-line frame (scaled with the frame height).
    pub size: f32,
    /// Text colour, sRGB + alpha.
    pub color: [u8; 4],
    /// Draw a background box behind each line.
    pub background: bool,
    /// Background box colour, sRGB + alpha.
    pub background_color: [u8; 4],
    pub align: CaptionAlign,
    pub anchor: CaptionAnchor,
    /// Distance from the anchored frame edge, as a fraction of the frame height.
    pub margin: f32,
    /// Line height as a multiple of the font size.
    pub line_spacing: f32,
    /// Text outline width in pixels at 1080 lines (0 = none).
    pub outline: f32,
    pub outline_color: [u8; 4],
    /// Font style within the family (`Regular`, `Medium`, `SemiBold`, `Bold Italic`…), resolved
    /// like graphic text: the nearest weight when the family has no face of that name.
    pub font_style: String,
    /// How the word being spoken shows. Left out of files while it is the default, so a project
    /// without animated captions saves as before.
    #[serde(skip_serializing_if = "is_default")]
    pub animation: CaptionAnimation,
    /// The colour of the word being spoken in an animated style, sRGB + alpha.
    #[serde(skip_serializing_if = "is_default_highlight")]
    pub highlight_color: [u8; 4],
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

fn is_default_highlight(c: &[u8; 4]) -> bool {
    *c == CaptionStyle::default().highlight_color
}

impl Default for CaptionStyle {
    fn default() -> Self {
        Self {
            font: "Inter".into(),
            size: 54.0,
            color: [255, 255, 255, 255],
            background: true,
            background_color: [0, 0, 0, 191],
            align: CaptionAlign::Center,
            anchor: CaptionAnchor::Bottom,
            margin: 0.08,
            line_spacing: 1.25,
            outline: 0.0,
            outline_color: [0, 0, 0, 255],
            font_style: "SemiBold".into(),
            animation: CaptionAnimation::None,
            highlight_color: [255, 210, 0, 255],
        }
    }
}

/// When one word of a caption is spoken, from the caption's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionWord {
    pub start: Tick,
    pub end: Tick,
}

/// One caption block on a caption track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caption {
    pub id: ClipId,
    /// Timeline start (sequence ticks).
    pub start: Tick,
    pub duration: Tick,
    /// Caption text; lines separated by `\n`.
    pub text: String,
    /// Speaker name (WebVTT `<v Name>` voice span).
    #[serde(default)]
    pub speaker: Option<String>,
    /// WebVTT cue identifier, kept for round trips.
    #[serde(default)]
    pub cue_id: Option<String>,
    /// WebVTT cue settings (`line:90% align:start`…), kept verbatim.
    #[serde(default)]
    pub settings: String,
    /// When each word of the text is spoken (from the transcript), one per word of the plain text
    /// in reading order, from the caption's start. Empty when unknown; read through
    /// [`Caption::word_spans`], which also copes with a list the text no longer matches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<CaptionWord>,
}

impl Caption {
    pub fn end(&self) -> Tick {
        self.start + self.duration
    }
    pub fn range(&self) -> TimeRange {
        TimeRange::new(self.start, self.duration)
    }
    /// The caption's text with markup removed and entities decoded (what is drawn).
    pub fn plain_lines(&self) -> Vec<String> {
        plain_text(&self.text).lines().map(str::to_string).collect()
    }
    /// When each word of the plain text is spoken, from the caption's start, inside the caption:
    /// [`Caption::words`] when it has one entry per word in time order, otherwise the words spread
    /// over the caption by their length (typed, imported or retyped captions).
    pub fn word_spans(&self) -> Vec<(Tick, Tick)> {
        let plain = plain_text(&self.text);
        let lens: Vec<usize> = plain.split_whitespace().map(|w| w.chars().count()).collect();
        let d = self.duration.max(Tick::ZERO);
        let inside = |t: Tick| t.clamp(Tick::ZERO, d);
        if !lens.is_empty() && self.words.len() == lens.len() && self.words.windows(2).all(|w| w[0].start <= w[1].start) {
            return self.words.iter().map(|w| (inside(w.start), inside(w.end).max(inside(w.start)))).collect();
        }
        // each word weighs its characters and the space after it
        let total: usize = lens.iter().map(|n| n + 1).sum();
        let at = |n: usize| Tick((d.0 as f64 * n as f64 / total.max(1) as f64).round() as i64);
        let mut done = 0;
        lens.iter()
            .map(|n| {
                let start = at(done);
                done += n + 1;
                (start, at(done))
            })
            .collect()
    }
    /// Move the caption's start to `start`, keeping each word at the sequence time it is spoken
    /// (a trimmed or split caption: the text stays where it is).
    pub fn set_start_keeping_words(&mut self, start: Tick) {
        let d = start - self.start;
        for w in &mut self.words {
            w.start -= d;
            w.end -= d;
        }
        self.start = start;
    }
}

/// A caption track (shown in the caption area above the video tracks).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptionTrack {
    pub id: TrackId,
    pub name: String,
    pub format: CaptionFormat,
    /// BCP-47 language tag (`en`, `fr-CA`…).
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub style: CaptionStyle,
    /// Track output (eye): shown in the Program monitor and burned in on export.
    pub enabled: bool,
    pub locked: bool,
    /// Follows inserts / extracts on other tracks.
    #[serde(default = "yes")]
    pub sync_lock: bool,
    /// Captions sorted by start, non-overlapping.
    pub captions: Vec<Caption>,
    /// WebVTT header blocks (STYLE / REGION / NOTE) kept for round trips.
    #[serde(default)]
    pub vtt_blocks: Vec<String>,
}

fn yes() -> bool {
    true
}

impl CaptionTrack {
    pub fn new(id: TrackId, name: String, format: CaptionFormat) -> Self {
        Self {
            id,
            name,
            format,
            language: "en".into(),
            style: CaptionStyle::default(),
            enabled: true,
            locked: false,
            sync_lock: true,
            captions: Vec::new(),
            vtt_blocks: Vec::new(),
        }
    }
    pub fn end(&self) -> Tick {
        self.captions.iter().map(Caption::end).max().unwrap_or(Tick::ZERO)
    }
    /// Caption covering `t`.
    pub fn caption_at(&self, t: Tick) -> Option<&Caption> {
        let idx = self.captions.partition_point(|c| c.start <= t);
        idx.checked_sub(1).map(|i| &self.captions[i]).filter(|c| t < c.end())
    }
    pub fn caption(&self, id: ClipId) -> Option<&Caption> {
        self.captions.iter().find(|c| c.id == id)
    }
    pub fn caption_mut(&mut self, id: ClipId) -> Option<&mut Caption> {
        self.captions.iter_mut().find(|c| c.id == id)
    }
    pub fn sort(&mut self) {
        self.captions.sort_by_key(|c| c.start);
    }
    /// Invariant check: captions sorted, positive duration, no overlaps.
    pub fn check(&self) -> Result<(), String> {
        self.check_bounds()?;
        for c in &self.captions {
            if c.duration.0 <= 0 {
                return Err(format!("{}: caption {:?} has non-positive duration", self.name, c.id));
            }
        }
        for w in self.captions.windows(2) {
            if w[0].end() > w[1].start {
                return Err(format!("{}: captions {:?} and {:?} overlap", self.name, w[0].id, w[1].id));
            }
        }
        Ok(())
    }
    /// Only the time bounds that keep caption arithmetic from overflowing (see `Track::check_bounds`).
    pub fn check_bounds(&self) -> Result<(), String> {
        for c in &self.captions {
            if !crate::bounded_time_range(c.start, c.duration) {
                return Err(format!("{}: caption {:?} is outside supported time bounds", self.name, c.id));
            }
        }
        Ok(())
    }
}

/// Strip `<…>` tags and decode the common HTML/WebVTT entities.
pub fn plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                // A tag runs to the next '>'.  Scan forward once; preserving an unterminated
                // tag as literal text must not rescan every later opening bracket.
                let mut literal = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '>' {
                        closed = true;
                        break;
                    }
                    literal.push(next);
                }
                if !closed {
                    out.push('<');
                    out.push_str(&literal);
                }
            }
            '{' if chars.peek() == Some(&'\\') => {
                // SSA-style override blocks some SRT files carry: {\an8}
                let mut literal = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    literal.push(next);
                }
                if !closed {
                    out.push('{');
                    out.push_str(&literal);
                }
            }
            '&' => {
                let rest: String = chars.clone().take(8).collect();
                let ents = [
                    ("amp;", '&'),
                    ("lt;", '<'),
                    ("gt;", '>'),
                    ("nbsp;", '\u{a0}'),
                    ("quot;", '"'),
                    ("apos;", '\''),
                    ("lrm;", '\u{200e}'),
                    ("rlm;", '\u{200f}'),
                ];
                if let Some((name, ch)) = ents.iter().find(|(n, _)| rest.starts_with(n)) {
                    for _ in 0..name.len() {
                        chars.next();
                    }
                    out.push(*ch);
                } else {
                    out.push('&');
                }
            }
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_saved_without_a_font_style_load_semibold() {
        let old = r#"{"font":"Inter","size":54.0,"color":[255,255,255,255],"background":true,"background_color":[0,0,0,191],
            "align":"Center","anchor":"Bottom","margin":0.08,"line_spacing":1.25,"outline":0.0,"outline_color":[0,0,0,255]}"#;
        let st: CaptionStyle = serde_json::from_str(old).unwrap();
        assert_eq!(st, CaptionStyle::default());
        assert_eq!(st.font_style, "SemiBold");
    }

    fn spoken(text: &str, duration: i64, words: &[(i64, i64)]) -> Caption {
        Caption {
            id: ClipId(1),
            start: Tick(1000),
            duration: Tick(duration),
            text: text.into(),
            speaker: None,
            cue_id: None,
            settings: String::new(),
            words: words.iter().map(|&(s, e)| CaptionWord { start: Tick(s), end: Tick(e) }).collect(),
        }
    }

    #[test]
    fn word_spans_follow_the_transcript_inside_the_caption() {
        let c = spoken("<b>Hello</b> big\nworld", 100, &[(-5, 10), (20, 40), (60, 130)]);
        let spans = c.word_spans();
        assert_eq!(spans.len(), 3, "one per word of the plain text, across lines");
        assert!(spans[1].0 > spans[0].0 && spans[2].0 > spans[1].0, "in time order: {spans:?}");
        assert!(spans.iter().all(|&(s, e)| s >= Tick::ZERO && s <= e && e <= c.duration), "inside the caption: {spans:?}");
    }

    #[test]
    fn without_matching_times_the_words_share_the_caption_by_length() {
        // no times, too few, or out of order: the same spread
        for words in [&[][..], &[(0, 10)][..], &[(50, 60), (0, 10), (70, 80)][..]] {
            let spans = spoken("a extraordinary b", 1000, words).word_spans();
            assert_eq!(spans.len(), 3);
            assert_eq!(spans[0].0, Tick::ZERO);
            assert_eq!(spans[2].1, Tick(1000), "the last word ends with the caption");
            assert!(spans.windows(2).all(|w| w[0].1 == w[1].0), "back to back: {spans:?}");
            assert!(spans[1].1 - spans[1].0 > (spans[0].1 - spans[0].0) * 5, "a long word takes longer: {spans:?}");
        }
        assert!(spoken(" \n ", 100, &[]).word_spans().is_empty());
    }

    #[test]
    fn a_new_start_keeps_the_words_where_they_are_spoken() {
        let mut c = spoken("one two", 100, &[(10, 30), (50, 90)]);
        let at = |c: &Caption| c.words.iter().map(|w| c.start + w.start).collect::<Vec<_>>();
        let before = at(&c);
        c.set_start_keeping_words(Tick(1040));
        assert_eq!(at(&c), before);
    }

    #[test]
    fn a_style_without_animation_saves_as_before_and_an_animated_one_comes_back() {
        let plain = serde_json::to_value(CaptionStyle::default()).unwrap();
        assert!(plain.get("animation").is_none() && plain.get("highlight_color").is_none(), "{plain}");
        let st = CaptionStyle { animation: CaptionAnimation::Pop, highlight_color: [1, 2, 3, 255], ..Default::default() };
        let back: CaptionStyle = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(back, st);
    }

    #[test]
    fn plain() {
        assert_eq!(plain_text("<i>Hello</i> &amp; <b>bye</b>"), "Hello & bye");
        assert_eq!(plain_text("{\\an8}Top"), "Top");
        assert_eq!(plain_text("a < b"), "a < b");
        assert_eq!(plain_text("<v Bob>Hi</v>"), "Hi");
    }

    #[test]
    fn malformed_caption_markup_is_preserved_without_repeated_suffix_scans() {
        let angle = "<".repeat(10_000);
        let ssa = format!("{{\\{}", "{".repeat(10_000));
        assert_eq!(plain_text(&angle), angle);
        assert_eq!(plain_text(&ssa), ssa);
    }

    #[test]
    fn caption_at() {
        let mut t = CaptionTrack::new(TrackId(1), "Subtitle".into(), CaptionFormat::Subtitle);
        for (i, s) in [0i64, 100, 300].iter().enumerate() {
            t.captions.push(Caption {
                id: ClipId(i as u64),
                start: Tick(*s),
                duration: Tick(50),
                text: format!("c{i}"),
                speaker: None,
                cue_id: None,
                settings: String::new(),
                words: Vec::new(),
            });
        }
        assert_eq!(t.caption_at(Tick(120)).unwrap().text, "c1");
        assert!(t.caption_at(Tick(160)).is_none());
        assert!(t.check().is_ok());
        assert_eq!(CaptionFormat::from_name("cea608"), Some(CaptionFormat::Cea608));
        assert_eq!(CaptionFormat::from_name("CEA-708"), Some(CaptionFormat::Cea708));
    }

    #[test]
    fn corrupt_caption_times_do_not_overflow_the_overlap_check() {
        let mut track = CaptionTrack::new(TrackId(1), "Subtitles".into(), CaptionFormat::Subtitle);
        for (id, start) in [(1, i64::MAX), (2, 10)] {
            track.captions.push(Caption {
                id: ClipId(id),
                start: Tick(start),
                duration: Tick(50),
                text: String::new(),
                speaker: None,
                cue_id: None,
                settings: String::new(),
                words: Vec::new(),
            });
        }
        let result = std::panic::catch_unwind(|| track.check());
        assert!(result.is_ok());
        assert!(result.unwrap().is_err());
    }
}
