Issue-Source: trace-sweep-divergence
Issue-Trace: geo-maps-sprites-style-color-variants
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-maps-sprites-style-color-variants geo-maps-vector-basemap-style-workflow
Issue-Shape-Id: com.amazonaws.geomaps#MapsService
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-VE:T.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-ch:national.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-ch:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-cy:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.height
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.y
Issue-Related: 20261202T081500Z-maps-geo-getsprites-sprite-index-plates-whose-published-figures-are-unread.md
Issue-Related: 20261205T120808Z-maps-geo-serves-emulator-authored-glyph-and-sprite.md

# GetSprites sprites.json reports the Swiss and Moldovan plates at the family box, and the offsets of the plates after them follow the run of plates whose footprints are still unread

## Operation
GetSprites

## Description
This carries the residual replay keys of
`20261202T081500Z-maps-geo-getsprites-sprite-index-plates-whose-published-figures-are-unread.md`,
which read the published footprint of `shield-SA:national`, `shield-TR:motorway`,
`shield-TR:motorway-long` and `shield-VE:T` into the catalog in
`services/service-com-amazonaws-geomaps-mapsservice/src/state.rs` (`ROUTE_SHIELD_BOXES`) and closed
ten of its seventeen members. Seven members of the same two steps still diverge.

AWS: recorded behaviour only (the model binds the body as an opaque `@httpPayload` Blob and says
nothing about its structure, so the recorded index is the requirement). Each entry of the index
carries that icon's own pixel `width`/`height` and the `x`/`y` where the sheet packs it, so an
entry's `x` is the running sum of the footprints of the plates listed before it on its row and its
`y` is the sum of the heights of the rows above it.

Emulator: 200 with the shield family's 20-pixel box in the dimension it has no published figure
for, and with the offsets of the plates after the still-unread run short by the accumulated
difference.

Cause 1 of 2 — two plates whose published figure the catalog has not read:
  - `shield-ch:national` — the catalog carries no row for it at all, so it is reported at the
    family's 20x20 box. `$.shield-ch:national.width`.
  - `shield-md:national` — the catalog carries its published width, 23, and reports the family's
    `SHIELD_HEIGHT` for its height. `$.shield-md:national.height`.
Fix: read each plate's published footprint into `ROUTE_SHIELD_BOXES`, in the same
`(name, width, height)` shape the plates beside them use. Do NOT derive a figure from the icon's
name or from a constant: a footprint is the published artwork's own size.

Cause 2 of 2 — the offsets that follow the run of plates whose footprints are still unread:
`$.shield-VE:T.x`, `$.shield-ch:national.x`, `$.shield-cy:national.x`, `$.shield-md:national.x` and
`$.shield-md:national.y`. Every one of these is the running sum of the plates BETWEEN the Taiwanese
run and them — the `shield-US-Hwy-*`, `shield-US-state`, `shield-UY`, `shield-ZM-roads`,
`shield-autostrade-*`, `shield-blue-*`, `shield-green-*`, `shield-kite-*`, `shield-mashreq` run and
the whole 37-plate `shield-hgv-*` family — whose own published footprints are the Issue-Keys of
`20261205T120808Z-maps-geo-serves-emulator-authored-glyph-and-sprite.md`. Those footprints are also
what moves the sheet's second row break, which is what puts `shield-md:national` on the third row
and so decides its `y`.
Fix: this cause cannot be closed before the footprints of that run are read, so close it together
with the sprite-index cause of the issue above, and verify both steps afterwards.

Why it matters: a client crops each icon out of `sprites.png` with the index's
`width`/`height`/`x`/`y`, so a plate reported at the wrong rectangle renders clipped or shows a
slice of its neighbour, and every entry after it on the row is cropped from the wrong place. The
response is 200, so nothing fails loudly.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built with the preceding fix: both
GetSprites sprite-index steps (geo-maps-sprites-style-color-variants#task#3 and
geo-maps-vector-basemap-style-workflow#task#3) answer 200. Ten of the seventeen members the
preceding issue carried now match the recorded index, and `$.shield-US-Hwy-1-2.x` lands on its
published offset 498. The seven members listed above still mismatch:

  - `$.shield-ch:national.width` and `$.shield-md:national.height`: the family's constant where the
    recorded index reports a figure of the plate's own.
  - `$.shield-VE:T.x` (on geo-maps-sprites-style-color-variants only), `$.shield-ch:national.x`,
    `$.shield-cy:national.x`, `$.shield-md:national.x`, `$.shield-md:national.y`: short by the
    accumulated difference of the plates between them, and `$.shield-md:national.y` reports the
    second row where the recorded index reports the third.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture geo-maps-sprites-style-color-variants, step task#3 — `GET
   /v2/styles/{Style}/{ColorScheme}/{Variant}/sprites/sprites.json` — and compare each entry's
   `width`/`height`/`x`/`y` with the recorded index.
3. Observe `shield-ch:national` and `shield-md:national` reported at the shield family's 20-pixel
   box in the dimension named above, and the `x` (and, past the row break, `y`) of the entries after
   the unread run short by the accumulated difference.
4. Replay fixture geo-maps-vector-basemap-style-workflow, step task#3 and compare the same members:
   the same plates diverge on the sheet that step requests.
5. The fix is confirmed when both steps replay with no member divergence on any of the keys above.
