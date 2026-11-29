# Local additions to the Smithy model snapshot

`com-amazonaws-mediatailor-mediatailor.json` in this directory is a snapshot of the
published model and is kept EXACTLY as shipped: it is a third-party artefact consumed at
build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a reader
of the crate's source and lost on the next refresh of the snapshot.

Two settings MediaTailor holds with a playback configuration are absent from that
snapshot. The shapes that carry them are declared from a small overlay model beside the
snapshot (`local-additions.json`), so each declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-codeconnections-codeconnections-20231201`
(`smithy-model/local-additions.json` + `src/ops/types/connection_types.rs`).

## A playback configuration holds an ad buffet mode for live and for VOD content

- **What AWS does**: the recorded `GetPlaybackConfiguration` 200 carries top-level
  `LiveAdBuffetMode` and `VodAdBuffetMode`, each the configuration's stored mode for that
  content kind. MediaTailor reports both on every read, including for a configuration
  stored before the setting existed, the way it always reports `InsertionMode` and
  `BeaconingConfiguration`. Recorded behaviour: the snapshot declares neither member and
  no shape of either name; the recorded Put response and the recorded list item carry
  neither, so the READ is the one surface they are declared on.
- **Where it is declared**: `src/ops/types/get_playback_configuration_types.rs` for the
  read and `src/ops/types/put_playback_configuration_types.rs` for the write that
  supplies them, each naming `local-additions.json`, which restates the members the
  snapshot declares for those two shapes against their own targets — so every length,
  range, value set, `jsonName` and `@required` marking is the snapshot's own — and adds
  the two. They are stored on the playback-configuration record
  (`state::PlaybackConfigurationRecord`) and read back by the one projection every view of
  a configuration goes through, so a read reports the modes the write retained; a write
  that names a side nothing stores `state::DEFAULT_AD_BUFFET_MODE` for it.
- **Why the member has no value set**: nothing published states one, so the overlay
  declares `AdBuffetMode` as an open string rather than inventing an enum. The only value
  the corpus evidences is the service default named above.

## What else is in the overlay

Only the shapes those two member lists target, and only as much of each as codegen reads:
`__string`, `__integerMin1`, `__mapOf__string`, the two configuration-alias maps,
`FunctionMapping` with its `EventName` key, `InsertionMode`, and the nested configuration
structures as bare structures — their own Rust types are generated from the snapshot, and
a nested structure serializes through that type's own declaration.

`tests/all/playback_configuration.rs` pins the round trip over a table of writes (both
sides named, one side named, neither) and that a read otherwise reports exactly what the
write stored; `tests/all/playback_configuration_logging.rs` pins that the read is the only
one of the three views carrying them. If the snapshot is ever refreshed with the two
members, the local declarations should give way to it: drop the `model = …` arguments and
delete the overlay.
