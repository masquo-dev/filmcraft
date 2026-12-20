//! Caption layout and burn-in.
//!
//! [`overlay`] lays out the caption showing on a track at a time with the track's
//! [`CaptionStyle`] (font style, size relative to a 1080-line frame, colour, background box, outline,
//! alignment, anchor and margin; WebVTT `line:N%` and `align:` cue settings override the style)
//! and rasterises it into a small premultiplied linear-light RGBA [`Overlay`] positioned in the
//! frame. Renderers composite overlays over the finished picture.
//!
//! An animated track style ([`CaptionAnimation`]) follows the word being spoken at the frame's
//! time ([`Caption::word_spans`]): it takes the highlight colour, and grows a little (Pop); with
//! Word by Word, the words after it are not drawn yet. Every word keeps its place in the line, so
//! nothing shifts as the caption plays.

use filmcraft_color::srgb_to_linear;
use filmcraft_project::{Caption, CaptionAlign, CaptionAnchor, CaptionAnimation, CaptionStyle, CaptionTrack, Sequence};
use filmcraft_time::{TICKS_PER_SECOND, Tick};

use filmcraft_text::{ParagraphStyle, StyleRun, TextStyle, layout, layout_rich, render};

/// Caption overlays are transient render resources, not source images. Keep one cue from
/// materialising an unbounded mask or RGBA buffer.
const MAX_OVERLAY_PIXELS: usize = 16 << 20;
const MAX_CAPTION_SIZE_1080: f32 = 256.0;
const MAX_OUTLINE_RADIUS: f32 = 64.0;

/// A rendered caption: premultiplied linear-light RGBA f32 pixels at `(x, y)` in the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Overlay {
    /// Composite over a premultiplied RGBA f32 canvas of `cw`×`ch` pixels.
    pub fn composite_onto(&self, canvas: &mut [f32], cw: usize, ch: usize) {
        for y in 0..self.h {
            let cy = self.y + y as i32;
            if cy < 0 || cy >= ch as i32 {
                continue;
            }
            for x in 0..self.w {
                let cx = self.x + x as i32;
                if cx < 0 || cx >= cw as i32 {
                    continue;
                }
                let s = &self.px[(y * self.w + x) * 4..(y * self.w + x) * 4 + 4];
                if s[3] <= 0.0 {
                    continue;
                }
                let i = (cy as usize * cw + cx as usize) * 4;
                let k = 1.0 - s[3];
                for c in 0..4 {
                    canvas[i + c] = s[c] + canvas[i + c] * k;
                }
            }
        }
    }
}

/// The caption face: the track's font family (Inter when empty or not installed) in the track's
/// font style (SemiBold when empty) at `px`.
fn caption_style(font: &str, font_style: &str, px: f32) -> TextStyle {
    let family = if font.trim().is_empty() { filmcraft_text::fonts::DEFAULT_FAMILY } else { font.trim() };
    let style = if font_style.trim().is_empty() { "SemiBold" } else { font_style.trim() };
    TextStyle { family: family.into(), style: style.into(), size: px, ..Default::default() }
}

fn lin(c: [u8; 4]) -> [f32; 4] {
    let a = c[3] as f32 / 255.0;
    [srgb_to_linear(c[0] as f32 / 255.0) * a, srgb_to_linear(c[1] as f32 / 255.0) * a, srgb_to_linear(c[2] as f32 / 255.0) * a, a]
}

/// Word-wrap one line to `max_w` pixels.
fn wrap(line: &str, ts: &TextStyle, max_w: f32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && filmcraft_text::measure(&cand, ts) > max_w {
            out.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = cand;
        }
    }
    out.push(cur);
    out
}

/// Placement overrides from WebVTT cue settings.
fn vtt_overrides(settings: &str) -> (Option<f32>, Option<CaptionAlign>) {
    let mut line = None;
    let mut align = None;
    for kv in settings.split_whitespace() {
        let Some((k, v)) = kv.split_once(':') else { continue };
        match k {
            "line" => {
                let v = v.split(',').next().unwrap_or("");
                if let Some(p) = v.strip_suffix('%').and_then(|p| p.parse::<f32>().ok()) {
                    line = Some((p / 100.0).clamp(0.0, 1.0));
                }
            }
            "align" => {
                align = match v {
                    "start" | "left" => Some(CaptionAlign::Left),
                    "end" | "right" => Some(CaptionAlign::Right),
                    "center" | "middle" => Some(CaptionAlign::Center),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    (line, align)
}

/// The byte ranges of the words of `line` (split at whitespace).
fn word_ranges(line: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, ch) in line.char_indices() {
        match (ch.is_whitespace(), start) {
            (true, Some(a)) => {
                out.push(a..i);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(a) = start {
        out.push(a..line.len());
    }
    out
}

/// How much the word being spoken has grown (Pop), `since` it started: up past its final size
/// and back within about a tenth of a second.
fn pop_scale(since: Tick) -> f32 {
    let k = (since.0 as f64 / TICKS_PER_SECOND as f64 / POP_SECONDS).clamp(0.0, 1.0) as f32;
    1.0 + POP_GROWTH * (1.0 - (1.0 - k).powi(3)) + POP_OVERSHOOT * (std::f32::consts::PI * k).sin()
}

/// Pop: how long the word takes to reach its size, its lasting growth and the overshoot on the way.
const POP_SECONDS: f64 = 0.12;
const POP_GROWTH: f32 = 0.12;
const POP_OVERSHOOT: f32 = 0.08;

/// The animated state of a caption at one time: the word being spoken (the last one started) and
/// whether the later ones wait (Word by Word).
struct Spoken {
    animation: CaptionAnimation,
    current: Option<usize>,
    since: Tick,
}

impl Spoken {
    fn shown(&self, k: usize) -> bool {
        self.animation != CaptionAnimation::WordByWord || self.current.is_some_and(|c| k <= c)
    }
}

/// Lay out and rasterise one caption for a `w`×`h` frame, as it is (no animation).
pub fn render_caption(c: &Caption, style: &CaptionStyle, w: usize, h: usize) -> Option<Overlay> {
    render_caption_at(c, style, w, h, None)
}

/// [`render_caption`] at `at` into the caption, which an animated track style follows. None, or
/// a style without animation, draws the caption as it is.
pub fn render_caption_at(c: &Caption, style: &CaptionStyle, w: usize, h: usize, at: Option<Tick>) -> Option<Overlay> {
    if w == 0 || h == 0 {
        return None;
    }
    let spoken = at.filter(|_| style.animation != CaptionAnimation::None).map(|t| {
        let spans = c.word_spans();
        let current = spans.iter().rposition(|s| s.0 <= t);
        Spoken { animation: style.animation, current, since: current.map_or(Tick::ZERO, |k| t - spans[k].0) }
    });
    let scale = h as f32 / 1080.0;
    let px = (style.size.clamp(4.0, MAX_CAPTION_SIZE_1080) * scale).clamp(4.0f32.min(h as f32), h as f32);
    let max_w = w as f32 * 0.9;
    let ts = caption_style(&style.font, &style.font_style, px);
    let mut lines: Vec<String> = Vec::new();
    // (speaker names are metadata; like Premiere, they are not burned in)
    for l in c.plain_lines() {
        lines.extend(wrap(l.trim(), &ts, max_w));
    }
    lines.retain(|l| !l.is_empty());
    if lines.is_empty() {
        return None;
    }
    let vm = filmcraft_text::fonts::face(filmcraft_text::resolve(&ts.family, &ts.style).face).metrics(px);
    let (asc, desc) = (vm.ascent, vm.descent);
    let lh = px * style.line_spacing.clamp(0.8, 4.0);
    let pad_x = (px * 0.3).round();
    let block_h = lh * lines.len() as f32;
    let (line_override, align_override) = vtt_overrides(&c.settings);
    let align = align_override.unwrap_or(style.align);
    let margin = style.margin.clamp(0.0, 0.45) * h as f32;
    let top = match (line_override, style.anchor) {
        (Some(f), _) => (f * h as f32).min(h as f32 - block_h),
        (None, CaptionAnchor::Top) => margin,
        (None, CaptionAnchor::Middle) => (h as f32 - block_h) / 2.0,
        (None, CaptionAnchor::Bottom) => h as f32 - margin - block_h,
    }
    .max(0.0)
    .round();
    let side = w as f32 * 0.05;
    let widths: Vec<f32> = lines.iter().map(|l| filmcraft_text::measure(l, &ts)).collect();
    let xs: Vec<f32> = widths
        .iter()
        .map(|&lw| match align {
            CaptionAlign::Left => side + pad_x,
            CaptionAlign::Right => w as f32 - side - pad_x - lw,
            CaptionAlign::Center => (w as f32 - lw) / 2.0,
        })
        .collect();
    let outline = (style.outline * scale).clamp(0.0, MAX_OUTLINE_RADIUS);
    // a popped word may grow past its line on every side
    let pop = spoken.as_ref().is_some_and(|sp| sp.animation == CaptionAnimation::Pop);
    let pop_pad = if pop {
        let widest = lines.iter().flat_map(|l| l.split_whitespace()).map(|wd| filmcraft_text::measure(wd, &ts)).fold(0.0, f32::max);
        ((POP_GROWTH + POP_OVERSHOOT) * (widest / 2.0 + px)).ceil()
    } else {
        0.0
    };
    let grow = outline.ceil() + 1.0 + pop_pad;
    let bx0 = xs.iter().zip(&widths).map(|(x, _)| x - pad_x - grow).fold(f32::MAX, f32::min).floor();
    let bx1 = xs.iter().zip(&widths).map(|(x, lw)| x + lw + pad_x + grow).fold(f32::MIN, f32::max).ceil();
    let by0 = (top - grow).floor();
    let by1 = (top + block_h + grow).ceil();
    // Text can be wider than the frame (an unbroken imported WebVTT word, for example). Raster
    // only the visible intersection; `draw` receives the original coordinates and clips into it.
    // The overlay's edges keep their own names: they used to shadow `left`/`top` above, and the
    // lines were then laid out from `top - grow`, which raised the text and the box by the outline
    // grow and left the bottom margin short by that much (#3363).
    let ov_left = bx0.clamp(0.0, w as f32);
    let ov_top = by0.clamp(0.0, h as f32);
    let ov_right = bx1.clamp(0.0, w as f32);
    let ov_bottom = by1.clamp(0.0, h as f32);
    if ov_right <= ov_left || ov_bottom <= ov_top {
        return None;
    }
    let (ox, oy) = (ov_left as i32, ov_top as i32);
    let (ow, oh) = ((ov_right - ov_left) as usize, (ov_bottom - ov_top) as usize);
    if ow.checked_mul(oh).is_none_or(|pixels| pixels > MAX_OVERLAY_PIXELS) {
        return None;
    }
    let mut cover = vec![0.0f32; ow * oh];
    let mut hi = vec![0.0f32; ow * oh];
    let mut bg = vec![0.0f32; ow * oh];
    // the words of the caption are numbered across its lines
    let mut first_word = 0;
    for (i, line) in lines.iter().enumerate() {
        let lt = top + lh * i as f32;
        let baseline = lt + (lh - (asc + desc)) / 2.0 + asc;
        let words = word_ranges(line);
        let k0 = first_word;
        first_word += words.len();
        // each word is its own style run, so it can be drawn on its own where the line sets it
        let (l, extents) = match &spoken {
            None => (layout(line, &ts, &ParagraphStyle::default()), Vec::new()),
            Some(_) => {
                let runs: Vec<StyleRun> = words.iter().map(|r| StyleRun { range: r.clone(), style: ts.clone() }).collect();
                let l = layout_rich(line, &ts, &runs, &ParagraphStyle::default());
                let extents: Vec<(f32, f32)> = words
                    .iter()
                    .enumerate()
                    .map(|(j, r)| {
                        let x0 = l.glyphs.iter().find(|g| usize::from(g.run) == j + 1).map_or(0.0, |g| g.x);
                        (xs[i] + x0, xs[i] + x0 + filmcraft_text::measure(&line[r.clone()], &ts))
                    })
                    .collect();
                (l, extents)
            }
        };
        // Word by Word: the box grows with the words shown on its line
        let shown_right = match &spoken {
            Some(sp) if sp.animation == CaptionAnimation::WordByWord => extents
                .iter()
                .enumerate()
                .filter(|(j, _)| sp.shown(k0 + j))
                .map(|(_, e)| e.1 - xs[i])
                .fold(None, |m: Option<f32>, r| Some(m.map_or(r, |m| m.max(r)))),
            _ => Some(widths[i]),
        };
        if style.background
            && style.background_color[3] > 0
            && let Some(line_w) = shown_right
        {
            let (x0, x1) = (xs[i] - pad_x, xs[i] + line_w + pad_x);
            let (y0, y1) = (lt, lt + lh);
            for y in (y0.floor() as i32).max(oy)..(y1.ceil() as i32).min(oy + oh as i32) {
                let fy = ((y as f32 + 1.0).min(y1) - (y as f32).max(y0)).clamp(0.0, 1.0);
                for x in (x0.floor() as i32).max(ox)..(x1.ceil() as i32).min(ox + ow as i32) {
                    let fx = ((x as f32 + 1.0).min(x1) - (x as f32).max(x0)).clamp(0.0, 1.0);
                    let j = (y - oy) as usize * ow + (x - ox) as usize;
                    bg[j] = (bg[j] + fx * fy).min(1.0);
                }
            }
        }
        let origin = render::at(xs[i], baseline.round());
        let mut m = filmcraft_text::Mask { w: ow, h: oh, a: std::mem::take(&mut cover) };
        let mut mh = filmcraft_text::Mask { w: ow, h: oh, a: std::mem::take(&mut hi) };
        match &spoken {
            None => render::draw(&l, &origin, &mut m, (ox, oy)),
            Some(sp) => {
                for (j, &(x0, x1)) in extents.iter().enumerate() {
                    let k = k0 + j;
                    let run = u16::try_from(j + 1).ok();
                    if !sp.shown(k) || run.is_none() {
                        continue;
                    }
                    if sp.current != Some(k) {
                        render::draw_run(&l, &origin, &mut m, (ox, oy), run);
                        continue;
                    }
                    // the word being spoken: highlighted, and grown about its middle for Pop, but
                    // never past the frame's sides nor over half the space to a word beside it
                    let (cx, cy) = ((x0 + x1) / 2.0, baseline.round() - (asc - desc) / 2.0);
                    let half = (x1 - x0) / 2.0;
                    let gap = [j.checked_sub(1).and_then(|p| extents.get(p)).map(|e| x0 - e.1), extents.get(j + 1).map(|e| e.0 - x1)]
                        .into_iter()
                        .flatten()
                        .fold(f32::INFINITY, f32::min);
                    let room = ((cx - side / 2.0).min(w as f32 - side / 2.0 - cx) / half.max(1.0)).min(1.0 + gap.max(0.0) / (2.0 * half).max(1.0)).max(1.0);
                    let g = if sp.animation == CaptionAnimation::Pop { pop_scale(sp.since).min(room) } else { 1.0 };
                    let xf = [g, 0.0, 0.0, g, cx + g * (xs[i] - cx), cy + g * (baseline.round() - cy)];
                    render::draw_run(&l, &xf, &mut mh, (ox, oy), run);
                }
            }
        }
        cover = m.a;
        hi = mh.a;
    }
    let stroke = if outline > 0.0 {
        let both: Vec<f32> = if spoken.is_some() { cover.iter().zip(&hi).map(|(a, b)| a.max(*b)).collect() } else { cover.clone() };
        dilate(&both, ow, oh, outline)
    } else {
        Vec::new()
    };
    let (tc, bc, oc, hc) = (lin(style.color), lin(style.background_color), lin(style.outline_color), lin(style.highlight_color));
    let mut out = vec![0.0f32; ow * oh * 4];
    for j in 0..ow * oh {
        let mut p = [0.0f32; 4];
        let over = |p: &mut [f32; 4], c: [f32; 4], a: f32| {
            if a > 0.0 {
                for k in 0..4 {
                    p[k] = c[k] * a + p[k] * (1.0 - c[3] * a);
                }
            }
        };
        over(&mut p, bc, bg[j]);
        if !stroke.is_empty() {
            over(&mut p, oc, stroke[j]);
        }
        over(&mut p, tc, cover[j]);
        over(&mut p, hc, hi[j]);
        out[j * 4..j * 4 + 4].copy_from_slice(&p);
    }
    Some(Overlay { x: ox, y: oy, w: ow, h: oh, px: out })
}

/// Upper bound on outline work for one caption: covered source pixels times disc offsets.
/// Typical captions stay far below it (1080p text with a 3 px outline is a few million); a
/// huge outline over a frame-sized block of text gets a thinner outline instead of stalling.
const MAX_OUTLINE_WORK: usize = 1 << 28;

/// The disc of radius `r`: `(dx, dy, weight)` with anti-aliased weights at the rim.
fn disc(r: f32) -> Vec<(i32, i32, f32)> {
    let ri = r.ceil() as i32;
    let mut offs = Vec::new();
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= r + 0.5 {
                offs.push((dx, dy, (r + 0.5 - d).clamp(0.0, 1.0)));
            }
        }
    }
    offs
}

/// Max-filter a coverage mask with a disc of radius `r`.
///
/// Only covered pixels contribute (the disc is symmetric, so spreading each covered pixel over
/// it gives the same maximum as gathering it at every output pixel), and the radius shrinks
/// until covered pixels times disc offsets fit [`MAX_OUTLINE_WORK`].
fn dilate(m: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let covered = m.iter().filter(|&&v| v > 0.0).count();
    let mut r = r;
    let mut offs = disc(r);
    while r > 0.0 && covered.saturating_mul(offs.len()) > MAX_OUTLINE_WORK {
        r = (r - 1.0).max(0.0);
        offs = disc(r);
    }
    let mut out = vec![0.0f32; w * h];
    for sy in 0..h as i32 {
        for sx in 0..w as i32 {
            let v = m[sy as usize * w + sx as usize];
            if v <= 0.0 {
                continue;
            }
            for &(dx, dy, wgt) in &offs {
                let (x, y) = (sx + dx, sy + dy);
                if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
                    let o = &mut out[y as usize * w + x as usize];
                    *o = o.max(v * wgt);
                }
            }
        }
    }
    out
}

/// The overlay for a caption track at timeline time `t` (None when nothing shows).
pub fn track_overlay(track: &CaptionTrack, t: Tick, w: usize, h: usize) -> Option<Overlay> {
    if !track.enabled {
        return None;
    }
    let c = track.caption_at(t)?;
    render_caption_at(c, &track.style, w, h, Some(t - c.start))
}

/// Overlays of every visible caption track of a sequence at `t`, bottom track first.
pub fn sequence_overlays(seq: &Sequence, t: Tick, w: usize, h: usize) -> Vec<Overlay> {
    seq.caption_tracks.iter().rev().filter_map(|tr| track_overlay(tr, t, w, h)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{CaptionFormat, ClipId, TrackId};

    fn cap(text: &str) -> Caption {
        Caption {
            id: ClipId(1),
            start: Tick(0),
            duration: Tick(100),
            text: text.into(),
            speaker: None,
            cue_id: None,
            settings: String::new(),
            words: Vec::new(),
        }
    }

    #[test]
    fn bottom_centre_with_box() {
        let st = CaptionStyle::default();
        let o = render_caption(&cap("Hello world"), &st, 1920, 1080).unwrap();
        // centred horizontally, in the lower part of the frame
        let cx = o.x as f32 + o.w as f32 / 2.0;
        assert!((cx - 960.0).abs() < 4.0, "centre {cx}");
        assert!(o.y > 800 && (o.y as usize + o.h) < 1080, "y {} h {}", o.y, o.h);
        // white text pixels exist and the box is dark translucent
        let mut white = 0;
        let mut boxy = 0;
        for p in o.px.chunks(4) {
            if p[3] > 0.99 && p[0] > 0.9 {
                white += 1;
            } else if p[3] > 0.7 && p[0] < 0.01 {
                boxy += 1;
            }
        }
        assert!(white > 500, "{white}");
        assert!(boxy > 1000, "{boxy}");
    }

    #[test]
    fn top_anchor_and_vtt_line() {
        let st = CaptionStyle { anchor: CaptionAnchor::Top, ..Default::default() };
        let o = render_caption(&cap("Top"), &st, 1280, 720).unwrap();
        assert!(o.y < 100);
        let mut c = cap("Line");
        c.settings = "line:50% align:start".into();
        let o = render_caption(&c, &CaptionStyle::default(), 1280, 720).unwrap();
        assert!((o.y - 360).abs() < 4, "{}", o.y);
        assert!(o.x < 120, "{}", o.x);
    }

    #[test]
    fn margin_is_a_fraction_of_frame_height() {
        // #1542: on a portrait sequence, a bottom-anchored caption with margin 0.31 sits with
        // its bottom edge 0.31 of the frame height above the bottom; the top anchor mirrors it.
        let st = CaptionStyle { anchor: CaptionAnchor::Bottom, margin: 0.31, size: 78.0, ..Default::default() };
        let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
        // the overlay pads the content by the outline grow (the default outline is 0, so by 1 px)
        let bottom = (o.y as usize + o.h) as f32;
        let expected = 1920.0 - 0.31 * 1920.0;
        assert!((bottom - expected).abs() <= 2.0, "bottom edge {bottom}, expected {expected}");
        let st = CaptionStyle { anchor: CaptionAnchor::Top, margin: 0.31, size: 78.0, ..Default::default() };
        let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
        assert!((o.y as f32 - 0.31 * 1920.0).abs() <= 2.0, "top edge {}, expected {}", o.y, 0.31 * 1920.0);
        // margin 0 and the 0.45 clamp stay inside the frame
        for margin in [0.0, 0.31, 0.45, 9.0] {
            let st = CaptionStyle { anchor: CaptionAnchor::Bottom, margin, size: 78.0, ..Default::default() };
            let o = render_caption(&cap("Hello world"), &st, 1080, 1920).unwrap();
            // the outline-grow padding plus ceil rounding may reach 2 px past the edge; the
            // composite clips it
            assert!(o.y >= 0 && o.y as usize + o.h <= 1922, "margin {margin}: y {} h {}", o.y, o.h);
        }
    }

    /// #3363: the box sits on the margin whatever the outline. The overlay's clipped edge used to
    /// shadow the computed `top`, so the lines were laid out from `top - grow` and both the text and
    /// the box rose by the outline grow. Both the text and the outline colour are transparent here,
    /// so the box is the only thing that paints and the lowest painted row is its bottom edge.
    #[test]
    fn the_box_sits_on_the_margin_whatever_the_outline() {
        for outline in [0.0f32, 2.0, 6.0] {
            let st = CaptionStyle {
                anchor: CaptionAnchor::Bottom,
                margin: 0.08,
                size: 54.0,
                outline,
                color: [255, 255, 255, 0],
                outline_color: [0, 0, 0, 0],
                background: true,
                background_color: [0, 0, 0, 255],
                ..Default::default()
            };
            let o = render_caption(&cap("Hello box"), &st, 960, 540).unwrap();
            let last = (0..o.h).rev().find(|&row| (0..o.w).any(|col| o.px[(row * o.w + col) * 4 + 3] > 0.0)).expect("the box is painted");
            let bottom = (o.y + last as i32) as f32 + 1.0;
            let want = 540.0 - 0.08 * 540.0;
            assert!((bottom - want).abs() <= 0.5, "outline {outline}: the box ends at {bottom}, the margin says {want}");
        }
    }

    #[test]
    fn a_frame_shorter_than_four_pixels_does_not_panic() {
        // The shared output-size contract allows heights from one pixel, but the font-size clamp
        // below used to take 4.0 and the frame height as its bounds and panic from one to three.
        for h in [1usize, 2, 3] {
            let o = render_caption(&cap("Short"), &CaptionStyle::default(), 1080, h);
            if let Some(o) = o {
                assert!(o.w <= 1080 && o.h <= h, "h {h}: {}x{}", o.w, o.h);
            }
        }
        // Four pixels is the shortest frame that keeps the four-pixel minimum, and it still renders.
        assert!(render_caption(&cap("Short"), &CaptionStyle::default(), 1080, 4).is_some());
    }

    #[test]
    fn wraps_and_composites() {
        let long = "word ".repeat(60);
        let o = render_caption(&cap(&long), &CaptionStyle::default(), 640, 360).unwrap();
        assert!(o.w <= 640 && o.h > 40, "{}x{}", o.w, o.h);
        let mut canvas = vec![0.0f32; 640 * 360 * 4];
        o.composite_onto(&mut canvas, 640, 360);
        assert!(canvas.chunks(4).any(|p| p[0] > 0.9));
    }

    #[test]
    fn overlay_is_clipped_to_the_frame_for_an_unbroken_word() {
        let o = render_caption(&cap(&"W".repeat(10_000)), &CaptionStyle::default(), 640, 360).unwrap();
        assert!(o.x >= 0 && o.y >= 0);
        assert!(o.w <= 640 && o.h <= 360, "{}x{}", o.w, o.h);
        assert!(o.w.checked_mul(o.h).unwrap() <= MAX_OVERLAY_PIXELS);
    }

    #[test]
    fn hostile_outline_is_bounded() {
        let st = CaptionStyle { outline: 1_000_000.0, ..Default::default() };
        let o = render_caption(&cap("Safe"), &st, 640, 360).unwrap();
        assert!(o.w <= 640 && o.h <= 360, "{}x{}", o.w, o.h);
    }

    /// The disc max-filter `dilate` used to be: every output pixel gathers every disc offset.
    /// `n` hundredths of a second.
    fn hs(n: i64) -> Tick {
        Tick(n * TICKS_PER_SECOND / 100)
    }

    /// A one-second "one two three" spoken at 0.1, 0.4 and 0.7 s; the track style animated, no box.
    fn spoken(animation: CaptionAnimation) -> (Caption, CaptionStyle) {
        let mut c = Caption { duration: hs(100), ..cap("one two three") };
        c.words = [10, 40, 70].iter().map(|&s| filmcraft_project::CaptionWord { start: hs(s), end: hs(s + 25) }).collect();
        (c, CaptionStyle { animation, background: false, size: 80.0, ..Default::default() })
    }

    /// Pixels in the highlight colour (yellow: little blue) and in the text colour (white), with
    /// the mean x of the highlighted ones in frame pixels.
    fn colours(o: &Overlay) -> (usize, usize, f32) {
        let (mut hi, mut text, mut sum) = (0, 0, 0.0);
        for (j, p) in o.px.chunks(4).enumerate() {
            if p[3] < 0.9 {
                continue;
            }
            if p[2] < 0.2 * p[3] {
                hi += 1;
                sum += (o.x + (j % o.w) as i32) as f32;
            } else if p[2] > 0.9 * p[3] {
                text += 1;
            }
        }
        (hi, text, if hi > 0 { sum / hi as f32 } else { f32::NAN })
    }

    #[test]
    fn the_highlight_follows_the_word_being_spoken() {
        let (c, st) = spoken(CaptionAnimation::Highlight);
        let at = |t: i64| colours(&render_caption_at(&c, &st, 1920, 1080, Some(hs(t))).unwrap());
        assert_eq!(at(0).0, 0, "nothing is spoken yet");
        let (a, b, d) = (at(15), at(45), at(95));
        assert!(a.0 > 100 && b.0 > 100 && d.0 > 100, "{a:?} {b:?} {d:?}");
        assert!(a.2 < b.2 && b.2 < d.2, "left to right: {} {} {}", a.2, b.2, d.2);
        // the rest of the line stays in the text colour
        assert!(b.1 > b.0, "{b:?}");
        // without a time, or without animation, the caption is drawn as it is
        assert_eq!(
            render_caption_at(&c, &st, 1920, 1080, None),
            render_caption(&c, &CaptionStyle { animation: CaptionAnimation::None, ..st.clone() }, 1920, 1080)
        );
    }

    #[test]
    fn word_by_word_shows_the_words_as_they_are_spoken_in_their_places() {
        let (c, st) = spoken(CaptionAnimation::WordByWord);
        let o = |t: i64| render_caption_at(&c, &st, 1920, 1080, Some(hs(t))).unwrap();
        let ink = |o: &Overlay| o.px.chunks(4).filter(|p| p[3] > 0.5).count();
        assert_eq!(ink(&o(0)), 0, "nothing before the first word");
        let (a, b, d) = (o(15), o(45), o(95));
        assert!(ink(&a) < ink(&b) && ink(&b) < ink(&d), "{} {} {}", ink(&a), ink(&b), ink(&d));
        // all words shown: as much ink as the whole caption, the overlay where it always is
        let whole = render_caption_at(&c, &CaptionStyle { animation: CaptionAnimation::Highlight, ..st.clone() }, 1920, 1080, Some(hs(95))).unwrap();
        assert_eq!(ink(&d), ink(&whole));
        assert_eq!((a.x, a.y, a.w, a.h), (d.x, d.y, d.w, d.h), "the words do not shift");
        // its box grows with the words shown
        let boxed = CaptionStyle { background: true, ..st.clone() };
        let shown = |t: i64| render_caption_at(&c, &boxed, 1920, 1080, Some(hs(t))).unwrap().px.chunks(4).filter(|p| p[3] > 0.5).count();
        assert!(shown(15) < shown(95), "{} {}", shown(15), shown(95));
    }

    #[test]
    fn pop_grows_the_word_being_spoken_and_leaves_the_others_in_place() {
        let (c, st) = spoken(CaptionAnimation::Pop);
        let highlight = CaptionStyle { animation: CaptionAnimation::Highlight, ..st.clone() };
        let popped = colours(&render_caption_at(&c, &st, 1920, 1080, Some(hs(45))).unwrap());
        let flat = colours(&render_caption_at(&c, &highlight, 1920, 1080, Some(hs(45))).unwrap());
        assert!(popped.0 as f32 > flat.0 as f32 * 1.1, "the spoken word is bigger: {} vs {}", popped.0, flat.0);
        assert!((popped.2 - flat.2).abs() < 3.0, "about its own middle: {} vs {}", popped.2, flat.2);
        assert_eq!(popped.1, flat.1, "the other words do not move or change");
        // the growth settles once the word has started
        assert!(pop_scale(Tick(0)) < pop_scale(Tick(TICKS_PER_SECOND / 20)));
        assert!(pop_scale(Tick(TICKS_PER_SECOND)) > 1.0);
    }

    #[test]
    fn a_popped_word_keeps_clear_of_its_neighbours() {
        let (mut c, st) = spoken(CaptionAnimation::Pop);
        c.text = "one extraordinary three".into();
        let o = render_caption_at(&c, &st, 1920, 1080, Some(hs(46))).unwrap();
        // the columns inked in the highlight colour and in the text colour never meet
        let column = |hi: bool| -> std::collections::BTreeSet<usize> {
            (0..o.w)
                .filter(|&x| {
                    (0..o.h).any(|y| {
                        let p = &o.px[(y * o.w + x) * 4..(y * o.w + x) * 4 + 4];
                        p[3] > 0.05 && (p[2] < 0.5 * p[3]) == hi
                    })
                })
                .collect()
        };
        let (hi, text) = (column(true), column(false));
        assert!(!hi.is_empty() && !text.is_empty());
        assert!(hi.is_disjoint(&text), "the popped word reaches a neighbour");
    }

    #[test]
    fn a_popped_word_stays_inside_the_frame() {
        let (w, h) = (360, 640);
        let mut c = Caption { duration: hs(100), ..cap("titres") };
        c.words = vec![filmcraft_project::CaptionWord { start: hs(0), end: hs(100) }];
        // the columns the highlighted word covers
        let span = |st: &CaptionStyle, t: i64| {
            let o = render_caption_at(&c, st, w, h, Some(hs(t))).unwrap();
            let cols: Vec<usize> = (0..o.w).filter(|&x| (0..o.h).any(|y| o.px[(y * o.w + x) * 4 + 3] > 0.5)).collect();
            (o.x as usize + cols[0], o.x as usize + cols[cols.len() - 1])
        };
        // a size at which the word fills most of the frame's width
        let flat = |size: f32| CaptionStyle { size, animation: CaptionAnimation::Highlight, background: false, ..Default::default() };
        let size = (40..=256).step_by(4).map(|s| s as f32).find(|&s| {
            let (a, b) = span(&flat(s), 50);
            (b - a) as f32 > 0.85 * w as f32
        });
        let size = size.expect("a size fills the frame");
        let (a, b) = span(&flat(size), 50);
        let (pa, pb) = span(&CaptionStyle { animation: CaptionAnimation::Pop, ..flat(size) }, 6);
        assert!(pa <= a && pb >= b, "it still grows: {a}..{b} -> {pa}..{pb}");
        assert!(pa > 0 && pb < w - 1, "but stays off the frame's edges: {pa}..{pb} of {w}");
    }

    #[test]
    fn an_animated_track_follows_the_time_of_the_frame() {
        let (c, st) = spoken(CaptionAnimation::Highlight);
        let mut tr = CaptionTrack::new(TrackId(1), "C1".into(), CaptionFormat::Subtitle);
        tr.style = st;
        tr.captions.push(Caption { start: hs(1000), ..c });
        let (a, b) = (track_overlay(&tr, hs(1015), 1920, 1080).unwrap(), track_overlay(&tr, hs(1075), 1920, 1080).unwrap());
        assert!(colours(&a).2 < colours(&b).2, "the highlight moves on as the caption plays");
        tr.style.animation = CaptionAnimation::None;
        assert_eq!(track_overlay(&tr, hs(1015), 1920, 1080), track_overlay(&tr, hs(1075), 1920, 1080));
    }

    fn reference_dilate(m: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
        let offs = disc(r);
        let mut out = vec![0.0f32; w * h];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let mut v = 0.0f32;
                for &(dx, dy, wgt) in &offs {
                    let (sx, sy) = (x + dx, y + dy);
                    if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                        v = v.max(m[sy as usize * w + sx as usize] * wgt);
                    }
                }
                out[y as usize * w + x as usize] = v;
            }
        }
        out
    }

    #[test]
    fn dilate_matches_the_gathering_max_filter() {
        let (w, h) = (37, 23);
        let m: Vec<f32> = (0..w * h).map(|i| if (i * 7919) % 11 < 3 { ((i % 5) as f32 + 1.0) / 5.0 } else { 0.0 }).collect();
        for r in [0.5, 1.0, 2.3, 4.0, 9.7] {
            assert_eq!(dilate(&m, w, h, r), reference_dilate(&m, w, h, r), "radius {r}");
        }
    }

    #[test]
    fn outline_work_is_bounded() {
        // A fully covered 4K-sized mask with the largest radius would be ~10^11 disc visits.
        let (w, h) = (3840, 2160);
        let m = vec![1.0f32; w * h];
        let started = std::time::Instant::now();
        let out = dilate(&m, w, h, MAX_OUTLINE_RADIUS);
        assert!(out.iter().all(|&v| v == 1.0));
        assert!(started.elapsed() < std::time::Duration::from_secs(60), "{:?}", started.elapsed());
    }

    #[test]
    fn outline_work_reduces_radius_for_a_mixed_mask() {
        // 55,536 covered pixels times the r=64 disc exceeds the work cap, so the radius shrinks
        // to roughly 39: the hole's center (50 px from its edge) stays clear, its rim does not.
        let (w, h) = (256, 256);
        let mut m = vec![1.0f32; w * h];
        for y in 78..178 {
            for x in 78..178 {
                m[y * w + x] = 0.0;
            }
        }
        let out = dilate(&m, w, h, MAX_OUTLINE_RADIUS);
        assert_eq!(out[128 * w + 128], 0.0);
        assert!(out[128 * w + 108] > 0.0);
    }

    #[test]
    fn outline_draws_around_text() {
        let st = CaptionStyle { background: false, outline: 4.0, outline_color: [255, 0, 0, 255], ..Default::default() };
        let o = render_caption(&cap("O"), &st, 1920, 1080).unwrap();
        assert!(o.px.chunks(4).any(|p| p[0] > 0.9 && p[1] < 0.05 && p[3] > 0.9), "red outline pixels");
    }

    #[test]
    fn track_font_is_used() {
        // the style's font used to be ignored (always Inter)
        let inter = render_caption(&cap("Hello world"), &CaptionStyle::default(), 1920, 1080).unwrap();
        let serif = CaptionStyle { font: "Noto Serif".into(), ..Default::default() };
        let serif = render_caption(&cap("Hello world"), &serif, 1920, 1080).unwrap();
        assert_ne!((inter.w, &inter.px), (serif.w, &serif.px), "Noto Serif renders like Inter");
        let mono = CaptionStyle { font: "jetbrains mono".into(), ..Default::default() };
        let mono = render_caption(&cap("Hello world"), &mono, 1920, 1080).unwrap();
        assert_ne!((inter.w, &inter.px), (mono.w, &mono.px), "JetBrains Mono renders like Inter");
    }

    #[test]
    fn unknown_or_empty_font_falls_back_to_inter() {
        let inter = render_caption(&cap("Hello"), &CaptionStyle::default(), 1280, 720).unwrap();
        for font in ["", "  ", "No Such Font 123"] {
            let st = CaptionStyle { font: font.into(), ..Default::default() };
            assert_eq!(render_caption(&cap("Hello"), &st, 1280, 720), Some(inter.clone()), "font {font:?}");
        }
    }

    /// A second copy of `render_caption` with the SemiBold face inlined, so an edit to the real one
    /// that nobody mirrors breaks the identity test and has to be explained. It is not a stored
    /// golden: both copies are code, so a defect they share is invisible here, which is how #3363
    /// survived 240 cases. Mirrored for the caption box settings (#3354-#3358) and for the margin fix
    /// (#3363), each time with a note saying that the difference is intended.
    #[allow(clippy::needless_range_loop)]
    fn reference_render_caption(c: &Caption, style: &CaptionStyle, w: usize, h: usize) -> Option<Overlay> {
        if w == 0 || h == 0 {
            return None;
        }
        let scale = h as f32 / 1080.0;
        let px = (style.size.clamp(4.0, MAX_CAPTION_SIZE_1080) * scale).clamp(4.0f32.min(h as f32), h as f32);
        let max_w = w as f32 * 0.9;
        let family = if style.font.trim().is_empty() { filmcraft_text::fonts::DEFAULT_FAMILY } else { style.font.trim() };
        let ts = TextStyle { family: family.into(), style: "SemiBold".into(), size: px, ..Default::default() };
        let mut lines: Vec<String> = Vec::new();
        // (speaker names are metadata; like Premiere, they are not burned in)
        for l in c.plain_lines() {
            lines.extend(wrap(l.trim(), &ts, max_w));
        }
        lines.retain(|l| !l.is_empty());
        if lines.is_empty() {
            return None;
        }
        let vm = filmcraft_text::fonts::face(filmcraft_text::resolve(&ts.family, &ts.style).face).metrics(px);
        let (asc, desc) = (vm.ascent, vm.descent);
        let lh = px * style.line_spacing.clamp(0.8, 4.0);
        let pad_x = (px * 0.3).round();
        let block_h = lh * lines.len() as f32;
        let (line_override, align_override) = vtt_overrides(&c.settings);
        let align = align_override.unwrap_or(style.align);
        let margin = style.margin.clamp(0.0, 0.45) * h as f32;
        let top = match (line_override, style.anchor) {
            (Some(f), _) => (f * h as f32).min(h as f32 - block_h),
            (None, CaptionAnchor::Top) => margin,
            (None, CaptionAnchor::Middle) => (h as f32 - block_h) / 2.0,
            (None, CaptionAnchor::Bottom) => h as f32 - margin - block_h,
        }
        .max(0.0)
        .round();
        let side = w as f32 * 0.05;
        let widths: Vec<f32> = lines.iter().map(|l| filmcraft_text::measure(l, &ts)).collect();
        let xs: Vec<f32> = widths
            .iter()
            .map(|&lw| match align {
                CaptionAlign::Left => side + pad_x,
                CaptionAlign::Right => w as f32 - side - pad_x - lw,
                CaptionAlign::Center => (w as f32 - lw) / 2.0,
            })
            .collect();
        let outline = (style.outline * scale).clamp(0.0, MAX_OUTLINE_RADIUS);
        let grow = outline.ceil() + 1.0;
        let bx0 = xs.iter().zip(&widths).map(|(x, _)| x - pad_x - grow).fold(f32::MAX, f32::min).floor();
        let bx1 = xs.iter().zip(&widths).map(|(x, lw)| x + lw + pad_x + grow).fold(f32::MIN, f32::max).ceil();
        let by0 = (top - grow).floor();
        let by1 = (top + block_h + grow).ceil();
        // Text can be wider than the frame (an unbroken imported WebVTT word, for example). Raster
        // only the visible intersection; `draw` receives the original coordinates and clips into it.
        // Mirrored at #3363: the lines used to be laid out from this shadowed `top`, which raised
        // the text and the box by the outline grow. That shift is the intended change of that fix,
        // and this copy is here so the next edit to `render_caption` has to say so out loud.
        let ov_left = bx0.clamp(0.0, w as f32);
        let ov_top = by0.clamp(0.0, h as f32);
        let ov_right = bx1.clamp(0.0, w as f32);
        let ov_bottom = by1.clamp(0.0, h as f32);
        if ov_right <= ov_left || ov_bottom <= ov_top {
            return None;
        }
        let (ox, oy) = (ov_left as i32, ov_top as i32);
        let (ow, oh) = ((ov_right - ov_left) as usize, (ov_bottom - ov_top) as usize);
        if ow.checked_mul(oh).is_none_or(|pixels| pixels > MAX_OVERLAY_PIXELS) {
            return None;
        }
        let mut cover = vec![0.0f32; ow * oh];
        let mut bg = vec![0.0f32; ow * oh];
        for (i, line) in lines.iter().enumerate() {
            let lt = top + lh * i as f32;
            if style.background && style.background_color[3] > 0 {
                let (x0, x1) = (xs[i] - pad_x, xs[i] + widths[i] + pad_x);
                let (y0, y1) = (lt, lt + lh);
                for y in (y0.floor() as i32).max(oy)..(y1.ceil() as i32).min(oy + oh as i32) {
                    let fy = ((y as f32 + 1.0).min(y1) - (y as f32).max(y0)).clamp(0.0, 1.0);
                    for x in (x0.floor() as i32).max(ox)..(x1.ceil() as i32).min(ox + ow as i32) {
                        let fx = ((x as f32 + 1.0).min(x1) - (x as f32).max(x0)).clamp(0.0, 1.0);
                        let j = (y - oy) as usize * ow + (x - ox) as usize;
                        bg[j] = (bg[j] + fx * fy).min(1.0);
                    }
                }
            }
            let baseline = lt + (lh - (asc + desc)) / 2.0 + asc;
            let l = layout(line, &ts, &ParagraphStyle::default());
            let mut m = filmcraft_text::Mask { w: ow, h: oh, a: std::mem::take(&mut cover) };
            render::draw(&l, &render::at(xs[i], baseline.round()), &mut m, (ox, oy));
            cover = m.a;
        }
        let stroke = if outline > 0.0 { dilate(&cover, ow, oh, outline) } else { Vec::new() };
        let (tc, bc, oc) = (lin(style.color), lin(style.background_color), lin(style.outline_color));
        let mut out = vec![0.0f32; ow * oh * 4];
        for j in 0..ow * oh {
            let mut p = [0.0f32; 4];
            let over = |p: &mut [f32; 4], c: [f32; 4], a: f32| {
                if a > 0.0 {
                    for k in 0..4 {
                        p[k] = c[k] * a + p[k] * (1.0 - c[3] * a);
                    }
                }
            };
            over(&mut p, bc, bg[j]);
            if !stroke.is_empty() {
                over(&mut p, oc, stroke[j]);
            }
            over(&mut p, tc, cover[j]);
            out[j * 4..j * 4 + 4].copy_from_slice(&p);
        }
        Some(Overlay { x: ox, y: oy, w: ow, h: oh, px: out })
    }

    /// Styles and captions existing projects use, at the frame sizes they are drawn at.
    fn reference_cases() -> Vec<(Caption, CaptionStyle, usize, usize)> {
        let (long, unbroken) = ("word ".repeat(40), "x".repeat(300));
        let texts = ["Hello world", "Two\nlines here", long.as_str(), unbroken.as_str(), "<i>Styled</i> &amp; done"];
        let styles = [
            CaptionStyle::default(),
            CaptionStyle { anchor: CaptionAnchor::Top, align: CaptionAlign::Left, size: 40.0, ..Default::default() },
            CaptionStyle { anchor: CaptionAnchor::Middle, align: CaptionAlign::Right, line_spacing: 1.6, ..Default::default() },
            CaptionStyle { outline: 3.0, background_color: [20, 40, 200, 128], margin: 0.31, ..Default::default() },
            CaptionStyle { background: false, font: "Noto Serif".into(), ..Default::default() },
            CaptionStyle { size: 200.0, margin: 0.0, anchor: CaptionAnchor::Top, ..Default::default() },
        ];
        let mut out = Vec::new();
        for (w, h) in [(1920, 1080), (1280, 720), (1080, 1920), (640, 360)] {
            for st in &styles {
                for t in texts {
                    let mut c = cap(t);
                    out.push((c.clone(), st.clone(), w, h));
                    c.settings = "line:30% align:end".into();
                    out.push((c, st.clone(), w, h));
                }
            }
        }
        out
    }

    #[test]
    fn default_style_renders_like_the_reference() {
        for (c, st, w, h) in reference_cases() {
            assert_eq!(render_caption(&c, &st, w, h), reference_render_caption(&c, &st, w, h), "{:?} {w}x{h} {st:?}", c.text);
        }
    }

    #[test]
    fn font_style_is_used() {
        // two styles of one family differ; an empty style is the default SemiBold
        let semi = render_caption(&cap("Hello world"), &CaptionStyle::default(), 1920, 1080).unwrap();
        for style in ["Regular", "Bold"] {
            let st = CaptionStyle { font_style: style.into(), ..Default::default() };
            let o = render_caption(&cap("Hello world"), &st, 1920, 1080).unwrap();
            assert_ne!((o.w, &o.px), (semi.w, &semi.px), "{style} renders like SemiBold");
        }
        let empty = CaptionStyle { font_style: " ".into(), ..Default::default() };
        assert_eq!(render_caption(&cap("Hello world"), &empty, 1920, 1080), Some(semi.clone()));
        // a style the family lacks falls back to the nearest weight, like graphic text
        let missing = CaptionStyle { font_style: "No Such Style".into(), ..Default::default() };
        assert!(render_caption(&cap("Hello world"), &missing, 1920, 1080).is_some());
    }

    #[test]
    fn hidden_track_draws_nothing() {
        let mut t = CaptionTrack::new(TrackId(1), "S".into(), CaptionFormat::Subtitle);
        t.captions.push(cap("x"));
        assert!(track_overlay(&t, Tick(5), 100, 100).is_some());
        t.enabled = false;
        assert!(track_overlay(&t, Tick(5), 100, 100).is_none());
    }
}
