# Captions

FilmCraft keeps captions on **caption tracks** in the sequence, shown in their own area above the
video tracks (as Premiere does). Caption tracks are saved in the `.fcproj` (project format
version 2; version 1 projects open with no caption tracks).

## Model

- **Caption track** (`CaptionTrack`, `crates/project/src/caption.rs`): name, format (`Subtitle`,
  `CEA-608`, `CEA-708`, `Teletext`), language, output eye (shown in the Program monitor and
  burned in on export), lock, sync lock, and a **track style**:
  font family and font style (`fontStyle`, default `SemiBold`, resolved like graphic text: the
  nearest weight when the family has no face of that name), font size (pixels at 1080 lines, scaled to the frame), text colour, background box and its colour,
  outline width and colour, alignment (left/centre/right), position (top/middle/bottom) and
  margin (a fraction of the frame height, default 0.08; `captions.setStyle` clamps it to 0–0.45),
  line spacing, and an **animation** with its highlight colour (below).
- **Caption**: in/out in exact `Tick`s, text (lines separated by `\n`; `<i>`, `<b>`, `<u>` kept
  as written), optional speaker, and the WebVTT cue id and cue settings, kept for round trips.
  Captions on a track never overlap. A caption made from a transcript also keeps when each of its
  words is spoken (`words`, from the caption's start, one per word of its text).

## Animated captions

A track's style can follow the word being spoken (Text panel style strip ▸ Caption animation;
`captions.setStyle {"animation": …, "highlightColor": …}`; or `transcript.createCaptions
{"animation": …}` for a new track):

| `animation` | Label | What shows |
|---|---|---|
| `none` (default) | No Animation | The caption as it is. |
| `highlight` | Highlight Word | The whole caption; the word being spoken is in the highlight colour (default `#ffd200`). |
| `wordByWord` | Word by Word | The words appear as they are spoken, the newest in the highlight colour; the box grows with them. |
| `pop` | Pop Word | The whole caption; the word being spoken is in the highlight colour and grows a little about its middle. |

The word being spoken is the last one that has started; every word keeps its place in the line, so
nothing shifts as the caption plays. Captions made from a transcript follow its word times; typed
and imported ones, and a caption whose text no longer has one time per word, spread their words over
their duration by length. Trims, splits, merges, inserts, extracts and speed changes keep each word
at the time it is spoken. The animation is drawn in the Program monitor and in exports that burn captions in
(**Burn Captions Into Video**, `burnCaptions`); caption files keep the text and times only.

The Text panel's **Style** menu also has three ready-made styles for short vertical videos, all big,
bold and centred a quarter of the frame up from the bottom, clear of what apps for short videos draw
over the bottom of the picture: **Social: Pop Word** (white with a black outline, the spoken word pops
in yellow), **Social: Word by Word** (the words appear as they are spoken, the newest in green) and
**Social: Boxed Highlight** (on a dark box, the spoken word in yellow). They apply in one undo step
(`captions.stylePreset.apply {"builtIn": "socialPop" | "socialWords" | "socialBox"}`) and can be
changed afterwards like any style. Short captions suit them best: `transcript.createCaptions
{"maxChars": 16, "lines": 2}`.

## Files

| Format | Import | Export | Notes |
|---|---|---|---|
| SubRip `.srt` | ✓ | ✓ | Forgiving reader (BOM, UTF-16, Windows-1252, CRLF, missing indexes, `,`/`.` ms, missing hours). |
| WebVTT `.vtt` | ✓ | ✓ | Keeps cue ids, cue settings, `<v Speaker>`, STYLE/REGION/NOTE blocks. `line:N%` and `align:` are honoured when drawing. |
| Scenarist SCC `.scc` | ✓ | ✓ | CEA-608 at 29.97 fps. Reads pop-on, roll-up and paint-on; writes pop-on with drop-frame (default) or non-drop timecode. SCC and MCC time codes (export and caption sidecars) count from the sequence's start timecode with its label kept (01:00:00:00 at 25 fps is 01:00:00;00), and import counts them back from it when the file starts at or after it. |

`File ▸ Import` (or dropping a file) recognises caption files by extension and content and adds a
new caption track to the open sequence (a sequence is created when none is open). Cue times are
snapped to the sequence's frames. `File ▸ Import ▸ Captions…` imports one caption file; when the import
skipped or changed part of it (stray text, a cue that ends before it starts), a dialog lists
`captions.import`'s `warnings` until Close. `File ▸ Export ▸ Captions…` (and **Export captions…** in the Text
panel) opens Caption Export Settings: pick the File Format (SRT, WebVTT, SCC, MCC, EBU STL, TTML or
DFXP; the last choice is offered next time) and, when the sequence has more than one caption track,
the Caption Track to write (the Text panel's button offers the track shown there; the menu starts on
the first track), then the file name in a save panel that offers only
that format. A name typed with another caption format's extension (`subs.srt` with WebVTT chosen)
is written in that format, since that is the file the save panel asked about; any other name gets
the chosen format's extension (`subs` becomes `subs.vtt`). If a file with that new name already
exists, nothing is exported, because the save panel only asked about replacing the name as typed.
For example, with WebVTT chosen, typing `keep` when `keep.vtt` already exists leaves `keep.vtt`
untouched and the status line says so; choosing `keep.vtt` itself in the save panel, which then asks
before replacing it, replaces it. Given a `path` (agents, the CLI), `captions.export` takes the
format from `format` or from the file extension. Its result's `warnings` names each character the file
cannot carry: SCC and MCC drop the ones CEA-608 has no code for (such as …) or send a close one
(’ as '), and the CEA-708 service in MCC sends `?` for the ones it has no code for (such as —).

An MCC has a packet only on the frames with caption data. **A Packet on Every Frame** in Caption
Export Settings (`"everyFrame": true`) writes one on every frame, with no caption data where there
is none, as SDI and frame-wrapped MXF (SMPTE 436M) carry them. It runs to where an Entire Sequence
export ends (the last video or audio clip, or the last caption when there is none). An export's MCC
sidecar does the same over the frames it exports with `"captionSidecarEveryFrame": true` on
`file.exportMedia`, next to `"captionSidecar": "mcc"`. It is written even when the sequence has no
captions or no caption track (empty packets only), and the option without `captionSidecar` is
refused. MCC is written at 29.97 fps, so both need 29.97 fps video (the sequence's, or
the export's frame rate) and are refused otherwise, and they cover at most 24 hours. On the desktop
the file is written as it is made, not held in memory; in the browser it is built in memory.
A ranged sidecar pads only the exported frames: it starts at the first exported frame, and after
the last one it has at most the clear of a caption still on screen there. So a caption that starts
at the first exported frame, or less than its loading time after it, has no frames before it to
load in (CEA-608 loads two characters a frame). The first caption is then painted on from its start frame
instead, so its text shows a few frames after that frame rather than up to about a second late; a
sparse sidecar loads it in the frames before the range.

Details of each format and the SCC encoder are in craft-libs' [`crates/captions/README.md`](https://github.com/storytold/craft-libs/blob/main/crates/captions/README.md); FilmCraft's side (track mapping, burn-in) is in [`crates/captions/README.md`](../crates/captions/README.md).

## Editing

| Command | Menu / shortcut | Params |
|---|---|---|
| `captions.newTrack` | Sequence ▸ Captions ▸ Add New Caption Track… (⌥⌘A) | `format`, `name`, `language` |
| `captions.add` | Sequence ▸ Captions ▸ Add Caption at Playhead (⌥⌘C) | `track`, `text`, `time`, `durationSeconds` (3) |
| `captions.next` / `captions.previous` | Sequence ▸ Captions ▸ Go to Next/Previous Caption Segment (⌥⌘↓/↑) | |
| `captions.showAll` / `captions.hideAll` | Sequence ▸ Captions | |
| `captions.split` | Text panel ✂; Razor tool on a caption (⇧: every caption track) | `caption`, `time` (default: every caption under the playhead) |
| `captions.merge` | Text panel | `captions` (consecutive, one track) |
| `captions.setText` | Text panel text field | `caption`, `text`, `speaker` |
| `captions.setTimes` | Text panel in/out fields | `caption`, `start…`/`end…` (`Time` ticks, `Frame`, `Seconds`, `Timecode`) |
| `captions.trim` | drag a caption edge in the timeline | `caption`, `edge` (`in`/`out`), `delta` or `deltaFrames` |
| `captions.move` | drag a caption in the timeline | `captions`, `delta` or `deltaFrames` |
| `captions.duplicate` | ⌥-drag a caption in the timeline | `captions`, `delta` or `deltaFrames` — copies on the same tracks, overwriting what is there |
| `captions.delete` | Edit ▸ Clear / Ripple Delete with captions selected | `captions`, `ripple` |
| `edit.copy` / `edit.cut` / `edit.paste` / `edit.pasteInsert` | ⌘C / ⌘X / ⌘V / ⇧⌘V with only captions selected | captions paste at the playhead on the tracks they came from, overwriting (Paste Insert pushes later captions on); Paste places whichever of clips or captions was copied last |
| `captions.select`, `captions.goTo` | click / number button | `captions`, `add` / `caption` |
| `captions.setTrack` | caption track header (eye, lock) | `track`, `name`, `format`, `language`, `enabled`, `locked`, `syncLock` |
| `captions.setStyle` | Text panel style strip | `track`, `font`, `fontStyle`, `size`, `color`, `background`, `backgroundColor`, `outline`, `outlineColor`, `align`, `anchor`, `margin`, `lineSpacing`, `animation` (`none`, `highlight`, `wordByWord`, `pop`), `highlightColor`, `reset` |
| `captions.copyStyle` / `captions.pasteStyle` | Text panel ▸ Style | `track` |
| `captions.stylePreset.apply` | Text panel ▸ Style | `track`, and `name` (a saved preset) or `builtIn` (`socialPop`, `socialWords`, `socialBox`) |
| `captions.stylePreset.save` / `.delete` / `.list` | Text panel ▸ Style | save: `track`, `name`; delete: `name`; list: saved `presets` and `builtIn` styles |
| `captions.deleteTrack` | | `track` |
| `captions.import` / `captions.export` | File ▸ Export ▸ Captions… | `path`; import: `name`, `language` (default: the file's TTML `xml:lang`, else `en`); export: `format`, `track`, `dropFrame`, `everyFrame` (MCC). TTML and DFXP exports write the track's language as `xml:lang` |
| `captions.list` | (query) | `track` — tracks, styles and captions with timecodes, and when each word of a caption shows as spoken (`words`: `[start, end]` sequence ticks; `wordTimes`: `transcript` or `estimated`) (a `track` that names no caption track is an error) |

Tracks are addressed by id or `"C1"`, `"C2"`… (top first). Edits are limited by neighbouring
captions and a one-frame minimum. Sync-locked caption tracks follow insert, extract, ripple delete and ripple trim
edits on the media tracks (a caption across an insert point is split). `Add Edit to All Tracks` (⇧⌘K)
also splits captions.

## Timeline and Text panel

- Caption rows: header with `C1…` badge, lock, output eye, name and format; caption blocks in
  violet showing their text (Arabic and Hebrew in reading order from the block's right edge). Click selects (⌘/⇧ adds), drag moves (the whole selection; ⌥-drag
  copies), edge drag trims, the Razor tool cuts, double-click
  opens the Text panel. Automation ids: `timeline.caption.<id>`,
  `timeline.captionTrack.C1[.locked|.enabled]`.
- **Text panel ▸ Captions**: search, track picker (also creates tracks of each format), add /
  split / merge / delete / export buttons, the list of segments with editable in/out timecodes
  and text (committed when the field loses focus), and the track style strip (font, font style, size, colour, box,
  alignment, position). The list keeps the caption under the playhead in view (centred as the
  playhead reaches it, not while a field is being edited). Automation ids: `text.tab.Captions`, `text.captions.add|split|merge|delete|export|search|track`,
  `text.captions.<id>.in|out|text|goto|row`, `text.captions.style.*`.

## Burn-in

The Program monitor shows the visible caption tracks. On export, `file.exportMedia`
`{"burnCaptions": true}` (Export mode: **Burn Captions Into Video**) draws them into every frame.
Captions are set in the track's font and font style (Inter SemiBold by default, OFL, bundled) by the text engine (`crates/text`: shaping,
kerning, bidi); italics/bold markup is not yet drawn differently. The captions of a nested sequence
are part of the nest's picture: they are drawn wherever the nest is shown, in the Program monitor
and in every export, whether or not the outer sequence shows or burns in its own.

Export mode warns (`export.captions.warning`) before a video export when enabled caption tracks have
visible text in the selected range that the file would not contain. Its **Burn Captions Into Video**
action (`export.captions.burn`) turns burn-in on, announces "Caption burning is enabled." and moves
focus to Send to Queue. The warning stays away when burn-in is on, for audio-only exports, when the
range has no visible text on an enabled track, and when a caption sidecar is set and the text is on
the sidecar's track. The sidecar holds only the first caption track, so text on other enabled tracks
still triggers the warning. Exporting without captions remains possible.

Without an Out point (and for Entire Sequence), an export ends with the last video or audio
clip: captions that run past it are cut there instead of adding black frames, and a caption
sidecar stops at the same point. Where no clip is left after the export's start (a sequence with
only captions, or an In point placed in the captions past the last clip), it ends with the
captions. An Out point or a custom range exports whatever it covers.
