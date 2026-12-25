# 0213. Colours joined as applications author them, computed in light, the panel once at the end

- Status: Accepted; supersedes [0134](0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md);
  supersedes in part
  [0206](0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)
  (the filter of a photo or a film drawn smaller); superseded in part by
  [0217](0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)
  (when a group takes an image, and of what size)
- Date: 2026-12-25

## Context

On 2026-12-25 the owner stated what Yuna's colours are for: "la fidélité colorimétrique de bout en
bout, en respectant l'intention artistique. Donc Yuna doit transmettre le signal des applis jusqu'à
l'écran sans le déformer" (faithful colours from end to end, the artistic intent respected; the
signal reaches the screen undistorted). They first asked for composition in 16-bit floats (FP16)
and linear light. [ADR-0134](0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md)
blended gamma 2.2 values everywhere, and left the blend primaries to Stage 5.

Read on 2026-12-25 ([survey](../survey.md#the-uses-of-a-desktop-read-on-2026-12-25)): KWin blends
gamma 2.2 values; Mutter and jay tried linear light and went back; wlroots' Vulkan renderer,
gamescope and Windows with Advanced Color blend in linear light.

Computed the same day on test images by throwaway scripts, not drawn by Yuna:

- **Translucency.** A dark terminal at 85 % over a bright wallpaper lets much more of it through in
  linear light than its author set.
- **Text drawn smaller.** Applications mix a glyph's coverage on encoded values, so averaging those
  gives the text the weight it has when drawn at the small size. At two thirds, an average in light
  makes dark text 16 % thinner and light text 17 % bolder, and is twice as far from the text drawn at
  that size (root mean square 14 levels of 255 against 8).
- **Pictures drawn smaller.** The reverse: encoded values lose 2 to 4 % of a photo's light, and
  17 to 25 % of a starry sky's; an average in light loses none.
- **The panel's primaries.** One translucent sRGB surface over another, each converted to the
  owner's wide-gamut panel before they are joined, ends at ΔE2000 1.8 on average and 21 at worst
  from what was authored; joined first and converted once, 0.06 and 0.45.

## Decision

The owner chose, on 2026-12-25, **each operation in the space that keeps its author's intent**.

- **Joining surfaces** (translucency, opacity, rounded corners, shadows) works on encoded values:
  gamma 2.2, a pure power, the space clients' sRGB is taken in, on every tier, in SDR and in HDR.
- **A window drawn smaller or larger** is filtered in that same space, both ways, so that its text
  keeps its weight and nothing jumps when its size crosses its own.
- **What is computed on light works in linear light, in floats**: colour conversions, tone and gamut
  mapping, blur, and the reduction of a photo, a film or a game, known by `content-type`, or of the
  wallpaper. A gain alone (night light, dimming) is exact on encoded values.
- **One set of blend primaries, BT.709**, whatever the panel. In FP16, values beyond 0 and 1 carry
  wider colours and brighter light.
- **The precision follows the content, never the tier**: FP16 as soon as a visible surface is HDR or
  leaves sRGB; otherwise integers, 10 bits a channel where the display's link carries 10, else 8.
- **The panel enters once, last**, over the whole joined picture: linear light, primaries, tone and
  gamut mapping, encoding, dither. Without a display profile nothing is converted, and Yuna blends
  straight into the output's buffer; a profile, or FP16, takes an intermediate image and one final
  pass over the damage. The order of
  [ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 5 stands.
- **Yuna maps only what exceeds the output**, in a window or fullscreen: what a player has already
  fitted to the display passes untouched.
- **A group is one picture.** A window with its subsurfaces, faded or rounded as a whole, is drawn
  into one image, then joined; otherwise its hidden parts show through.
- **A cross-fade is one mix of two pictures**: in light between two images of one window, encoded
  between two themes.
- **The shader is the reference**, checked in CI by captures against a model in 64-bit floats. A
  step moves to the display hardware, per display engine, once measured there: at most one code of
  the link away, no code of a ramp lost, nothing seen when the plane is taken or left.
- **The blend target is data**: its primaries, its curve, the luminance of 1.0, its format and its
  alpha bits. An underlay needs 8 alpha bits.
- **When.** Stage 2a draws SDR as above, with no conversion; before Vulkan is the default (M2.9),
  the groups and the blend target's curve and luminance are in. HDR, FP16, profiles, mapping and
  the reduction in light are Stage 5's. What an output announces stays
  [ADR-0128](0128-hdr-virtual-outputs-and-when-colour-is-chosen.md)'s.

## Alternatives considered

- **Everything in FP16 and linear light, always**, the owner's first words: exact as optics, one
  rule. Rejected: translucency and reduced text unlike what their authors set, HDR's cost paid at all
  times, frames probably lost on the laptop.
- **Linear light in HDR alone**, close to Windows: SDR intact, but a translucent window changes when
  HDR is turned on, the reason KWin left linear light.
- **Every reduction in linear light**, the design's first draft: exact for pictures, wrong for text.
- **Each surface converted to the panel's primaries before it is joined**, as KWin: no intermediate
  image, but translucency drifts on a wide-gamut panel.
- **Hardware steps only where they give the same bits**: no display engine would pass; the kernel's
  own tests let amdgpu differ by 13 codes.

## Consequences

- **An ordinary SDR desktop costs nothing more.** On a 4K output, a final pass costs 65 to 122 µs of
  the 4,167 a frame has at 240 Hz, taken from the measures of the night light on the RX 9070 XT, and
  its image 32 MiB in 10 bits or 63 in FP16. A whole HDR composition is estimated at 211 to 318 µs.
  A fullscreen surface scanned out directly pays none of it.
- The GPU's memory in HDR passes the SDR budget of
  [ADR-0209](0209-the-budgets-of-a-frame-and-memory-on-the-new-high-tier-a-game-measured-with-the-gpu-kept-awake.md):
  Stage 5 sets HDR's own, against KWin and Mutter in HDR the same day.
- A group faded or rounded needs an image of its size while it lasts, counted in the renderer's
  budget.
- Clients that author translucency in linear light are joined as the others: a known inaccuracy.
- Left to Stage 5: the curves of tone and gamut mapping, put to the owner; which SDR mode of the
  owner's monitor is the reference; the 16-bit `wl_shm` formats darktable needs; asking HDMI for RGB
  and saying when it is refused; the hardware cursor under HDR, whose plane converts nothing.

## Validation and reconsideration

Evidence: the sources and scripts of 2026-12-25, a challenge of the draft that overturned its rule
for reductions, and [measurements](../measurements.md) for the costs. The owner chose on computed
pictures of the terminal, the text and the night sky.

Assumed: the laptop's costs, and that weight matters more than light in moving text, not judged by
eye. M2.9's switch and Stage 5's captures check the rule: the ramp test of `yuna-render` in each band
of luminance, a group at half opacity against its picture, a translucent stack against its author's
colours. Proposed again if the owner's eye on the real screen, or a probe, contradicts it.
