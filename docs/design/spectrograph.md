# Spectrograph

Status: implemented (PLAN §3.4 "Spectrograph (one, GPU texture)", §8.1 "scrolling texture +
colormap LUT"). User-facing description: `docs/user-guide.md` → *Spectrograph*.

## What the operator sees

**G** steps the spectrum pane's views, one at a time, as it steps the SPL pane's: spectrum →
spectrograph → 3D spectrograph (where the GPU allows it, `spectrograph-3d.md`) → spectrum
(kept with the pane as `LayoutPane.spectrum_view`, so the layout and its measurement carry
it). The spectrograph takes the whole pane under the banners (with **W** / F11, the whole
screen), its caption carrying the spectrum's window and calibration and its freshness tag.
Frequency runs across on the spectrum's own log axis, zoomed and panned as the spectrum is.
Time runs down, the newest frame at the top, over the history length
(**Shift+B**: 10 → 30 → 60 → 120 s, default 30 s, kept with the measurement as `spectrograph_span_s`). Level is colour, through the theme's
colormap (viridis: perceptually uniform, readable with the common colour-vision
deficiencies), over the pane's level range for the measurement's scale — the range the level
keys (Ctrl+I/O, Ctrl+↑/↓, Shift+Home, Ctrl+Home) and the mouse already move. A colour bar on
the right shows that range with its dB labels. A click in the spectrograph sets the cursor's
frequency and time; the line above the plot reads `1.00 kHz · 4.2 s ago · −32.0 dBFS`.

Why one view a pane, not the spectrum over its spectrograph: an operator reading a
spectrograph often wants the instantaneous curve beside it (Smaart does the same), but how
much of the screen each gets, and whether they sit side by side at all, is the layout's
business. Two panes on one measurement give it: each its own view, sized and turned with the
other panes. Stacked in one column they share the frequency axis's pixels
(`ac2_scene::freq_column`: the spectrum keeps the spectrograph's right margin, its colour
bar), so a frequency is at the same x in both.

## Data: no wire change

The source is the spectrum / RTA frames the pane already receives (live spectrum columns are
display-sized log columns, `docs/protocol.md`). No new DSP, no new
topic, no `PROTO_VERSION` bump, nothing in the session format: the history is display state
of the UI, like peak hold, kept only while the spectrograph is shown.

`ac2_scene::spectrograph::SpectrographHistory` (pure, unit-tested):

- **Frequency rows.** On the first frame of a grid the columns' band edges are mapped once
  onto rows evenly spaced in log frequency, 96 per octave (the daemon's display columns per
  octave), from the lowest positive edge to the highest, at most 2048. Each row is the
  highest level among the columns overlapping it: a tone in one narrow column keeps its
  level, a wide column (a third-octave band, a low single-bin FFT column) fills every row it
  covers. Invalid RTA bands and NaN bins are no value.
- **Time slots.** 30 a second (`SLOTS_PER_S`, the network publish period), at most 4096
  (`MAX_SLOTS`, a Pi 4 class GPU's texture side), on the audio's own
  time (the session's sample clock), not by arrival, so link jitter does not stretch the
  picture. A frame goes in at the middle of the audio it was made from, which each frame
  states per band (`SpecMeta.centres`), so a sound stands at the time it was made and a click
  is level over frequency; the slots between there and the frame's end stay empty until the
  frames centred on them arrive. Two frames in one slot keep the higher level per row (what a pixel over several
  slots shows too).
- **A frame stands for the time since the previous one.** A long FFT updates a few times a
  second; and the link does not deliver a frame that draws the same as the previous one (a
  steady spectrum, digital silence). Both leave slots without a frame that are not missing
  data, so they hold the previous frame — the same `Arc`, no copy.
- **Gaps.** A stream the client marks STALE, or a measurement that is not running, marks a
  break: the slots until the next frame stay empty and draw as the plot background. More than
  a history between frames, or the capture clock going back, starts over. A new grid (FFT
  length, band fraction) or level scale (calibration on or off) starts over: their rows or
  units cannot share a colour field. A change of history length starts over.
- **Memory.** One `Arc<[f32]>` per distinct frame, at most one per slot: 120 s is 3600 slots,
  29 MB at most at `MAX_ROWS`; a 20 Hz – 20 kHz spectrum has under half the rows.

## Rendering

`ac2-plot` draws a ring heatmap (R32Float texture, colormap LUT texture, `textureLoad` only —
R32Float is not filterable without an optional feature):

- **Columns by identity instead of upload lists.** A `Heatmap` carries its whole ring as
  `Vec<Option<Arc<[f32]>>>`. The renderer keeps the `Arc` it last uploaded at each ring
  position and uploads a position only when the scene holds another one there (pointer
  comparison is sound because the renderer's own reference keeps the allocation alive). A
  scene can be built, dropped (egui discards passes), rebuilt at another size or painted by
  two renderers without losing or repeating an upload, which an "uploads since the previous
  frame" list cannot; a new frame costs the slots it wrote, one `write_texture` per run of
  adjacent changed slots.
- **Time up.** `HeatmapAxes::TimeUp` draws columns bottom to top and rows left to right, so
  frequency is horizontal under the spectrum.
- **Max over a pixel.** Where a pixel covers several cells the shader shows the highest
  (up to 4 taps per axis, spread evenly beyond that), like `max_per_pixel` for the curve:
  30 s of history in 300 pixel rows is 3 slots a pixel, and nearest sampling would let short
  events flicker in and out as the picture scrolls. Magnified cells stay nearest-neighbour.
- **Zoom and pan move the rect, not the data.** The heatmap's rect is where the rows' full
  frequency span lies on the current axis (often wider than the plot), clipped to the plot.
  The level range is a uniform. Neither re-uploads.
- **Idle.** The pane's scene is rebuilt only when its frames change, so nothing
  is uploaded or drawn while nothing new arrives.
- **Pi 4 class limits.** The ring texture is rows × slots ≤ 2048 × 4096 texels (V3D allows
  4096 per side); the LUT is 256 × 1.

The colour bar is a one-column heatmap of the level range through the same LUT, so the bar
and the picture cannot disagree.

## Tests

- `ac2-scene` (`spectrograph/tests/`): row resampling (narrow tone, wide low columns,
  invalid bands), ring capacity and scroll, hold between frames sharing one allocation, gaps
  after a break, overflow and clock reset, max within a slot, grid / scale change, the scene
  (rect on the axis, same columns after zoom, colour range with offset, stale opacity, axis
  labels, colour-bar labels, caption, cursor readout, empty states).
- `ac2-plot` (`tests/it/render.rs`): scroll is a rotation, columns follow identity (replace,
  empty, fresh renderer equal), NaN transparent and release, time-up is the transpose, a
  pixel shows its highest cell; the golden `heatmap_scroll` is unchanged.
- `ac2-e2e`: `tests/it/panes/streams.rs` `spectrograph_from_an_empty_daemon` (session, spectrum
  from the palette, G, the rig's noise fills it, cursor readout, C, the history length, stopped caption,
  G alone, W full size, level keys, G clears); GPU snapshots (`ac2-ui`) `tests/it/ui/views.rs` `spectrograph`
  and `spectrograph_alone` from a pinned 25 s sweep with a gap.

## Open

- Only the pane's measurement is drawn; a second spectrograph (or one per measurement in a
  stack) is not planned (PLAN: "one").
- The history is not kept across app restarts or while hidden.
- Only viridis; a second map (magma for the light theme) would need its own fitted table and
  the theme switch.
- Time is anchored to the newest frame, not to the wall clock: a stalled stream does not
  scroll (no repaints while idle), and the STALE banner says how old the newest frame is.
