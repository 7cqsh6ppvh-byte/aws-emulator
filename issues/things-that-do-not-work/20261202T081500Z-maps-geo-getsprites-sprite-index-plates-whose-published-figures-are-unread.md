Issue-Source: trace-sweep-divergence
Issue-Trace: geo-maps-sprites-style-color-variants
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: geo-maps-sprites-style-color-variants geo-maps-vector-basemap-style-workflow
Issue-Shape-Id: com.amazonaws.geomaps#MapsService
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-SA:national.height
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-SA:national.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TR:motorway-long.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TR:motorway-long.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TR:motorway.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TR:motorway.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TW:expressway.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TW:freeway.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-TW:provincial.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-VE:T.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-VE:T.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-ch:national.width
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-ch:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-cy:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.height
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.x
Issue-Key: maps.geo|GetSprites|2xx->2xx|$.shield-md:national.y
Issue-Related: 20261128T125351Z-maps-geo-getsprites-sprites-json-icon-metadata-is-a-uniform.md
Issue-Related: 20261201T230016Z-maps-geo-serves-emulator-authored-glyph-sprite-sheet.md

# GetSprites sprites.json still reports the family box for the plates whose published footprint the catalog has not read

## Operation
GetSprites

## Description
This carries the residual replay keys of
`20261128T125351Z-maps-geo-getsprites-sprites-json-icon-metadata-is-a-uniform.md`, which closed the
uniform-grid defect for every plate whose published figure was available: the sprite index now
reports each icon's own published width/height and the packed offset that follows from the plates
listed before it on the row. Seventeen members of the same two steps still diverge, because the
catalog in `services/service-com-amazonaws-geomaps-mapsservice/src/state.rs`
(`ROUTE_SHIELD_BOXES`) has no published figure for the plates below, and so reports them at the
shield family's box.

AWS: recorded behaviour only (the model binds the body as an opaque `@httpPayload` Blob and says
nothing about its structure, so the recorded index is the requirement). Each entry of the index
carries that icon's own pixel width/height and the `x`/`y` where the sheet packs it.

Emulator: 200 with the family's 20-pixel box for these plates, and with the `x`/`y` of the entries
after them short by the accumulated difference.

Plates whose published footprint is not read yet:
  - `shield-SA:national` (width and height)
  - `shield-TR:motorway`, `shield-TR:motorway-long` (width)
  - `shield-VE:T` (width; its published height, 26, is carried)
  - `shield-ch:national` (width)
  - `shield-md:national` (height; its published width, 23, is carried)

Offsets that follow from them, and so cannot be right until they are: `shield-TR:motorway*.x`,
`shield-TW:expressway/freeway/provincial.x`, `shield-VE:T.x`, `shield-ch:national.x`,
`shield-cy:national.x`, `shield-md:national.x`/`.y`. The last four also depend on the published
widths of the plates between them — the `shield-US-Hwy-*`, `shield-UY`, `shield-ZM-roads`,
`shield-autostrade-*`, `shield-blue-*`, `shield-green-*`, `shield-kite-*`, `shield-mashreq` run and
the whole `shield-hgv-*` family — which `20261201T230016Z-maps-geo-serves-emulator-authored-glyph-sprite-sheet.md`
owns together with the atlas bytes themselves, so closing this one is best done with that one.

Why it matters: a client crops each icon out of `sprites.png` with the index's `width`/`height`/`x`/
`y`, so a plate reported at the wrong rectangle renders clipped or shows a slice of its neighbour,
and every entry after it on the row is cropped from the wrong place. The response is 200, so nothing
fails loudly.

Fix: read the published footprint for the plates above into `ROUTE_SHIELD_BOXES` (the same catalog
and the same `(name, width, height)` shape the plates beside them use) so the index reports each of
them at its own rectangle and the offsets after them follow. Do NOT derive a figure from the icon's
name or from a constant: a footprint is the published artwork's own size, which is what the already
closed issue above reports as the defect.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built with the preceding fix: both
GetSprites sprite-index steps (geo-maps-sprites-style-color-variants#task#3 and
geo-maps-vector-basemap-style-workflow#task#3) answer 200 and no longer diverge on 43 of the 60
members the preceding issue carried; the 17 members listed above still mismatch, every one of them a
`width`, `height`, `x` or `y` of the plates named above.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture geo-maps-sprites-style-color-variants, step task#3 — `GET
   /v2/styles/{Style}/{ColorScheme}/{Variant}/sprites/sprites.json` — and compare each entry's
   `width`/`height`/`x`/`y` with the recorded index.
3. Observe that the plates listed above come back at the family's 20-pixel box, and that the `x`
   (and, past the row break, `y`) of the entries after them is short by the accumulated difference.
4. Replay fixture geo-maps-vector-basemap-style-workflow, step task#3 and compare the same members:
   the same plates diverge on the sheet that step requests.
5. The fix is confirmed when both steps replay with no member divergence on any of the keys above.
