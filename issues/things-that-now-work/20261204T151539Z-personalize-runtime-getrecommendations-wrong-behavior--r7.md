Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 76ede286695ea40fc8d2a7f8695a32c833240a83

# The ingested interaction rows are documented "oldest first" but are concatenated per event tracker, and only the overflow path ever sorts them

_Filed: 2026-12-04T15:15:39Z_
_Operation: GetRecommendations | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `76ede286695ea40fc8d2a7f8695a32c833240a83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::ingested` states three times that the recorded-interaction rows an inference call reads are held oldest first: the two fields of `Ingested` (`interactions` / `action_interactions`) and the per-entry accessor `RecordedInteractions::of`. The code that builds those vectors does not establish that order. `read()` walks the dataset group's event trackers one at a time and pushes each tracker's ENTIRE stream before moving to the next, so with more than one tracker in a group the combined vector is in tracker-key order, not time order: every row of the tracker visited first precedes every row of the tracker visited second, whatever instant each row carries. `recorded()` then copies that same push order into `RecordedInteractions.rows[entry_id]`, which is the slice whose doc comment repeats the "oldest first" claim.

The only place the promised order IS established is the overflow path: `retain_most_recent` sorts by `received_at` — but exclusively inside the `rows.len() > MAX_LIVE_INTERACTIONS` branch it uses to drop the excess. So one and the same function family produces time-ordered rows when the bound is exceeded and tracker-ordered rows otherwise, and the invariant three doc comments publish holds only in the rarer of the two cases.

No response of this service changes today, because every consumer of the slice is order-insensitive: a filter clause over an interaction dataset is evaluated with `facts.interactions.iter().any(..)` (`filter.rs:1197-1200`) and the popularity term only counts rows (`ingested.rs:569-574`). That is exactly why this is LOW: the defect is that a published invariant of the shared state module is false, so the next reader that honours it — a "latest interaction wins" column read, a `.first()`/`.last()`, or any new clause form that is not a pure existence test — silently gets the wrong row with nothing in this crate to flag it.

## Evidence

Documented rule, three times, in this crate:

`src/state/ingested.rs:126-129`:
```
    /// The item interactions the group's trackers recorded, oldest first.
    interactions: Vec<Interaction>,
    /// The action interactions the group's trackers recorded, oldest first.
    action_interactions: Vec<Interaction>,
```
`src/state/ingested.rs:145-148`:
```
    /// The interactions this user recorded for `entry_id`, oldest first — empty when the
    /// user never interacted with it.
    pub fn of(&self, entry_id: &str) -> &[BTreeMap<String, String>] {
```

The code under it, `src/state/ingested.rs:275-303` — one tracker's whole stream is appended before the next tracker is read, so ordering follows the tracker map, not `received_at`:
```
    for tracker in store
        .event_trackers
        .values()
        .filter(|tracker| tracker.dataset_group_arn.as_deref() == Some(dataset_group_arn))
    {
        for event in &tracker.events {
            ...
            live.interactions.push(Interaction {
                ...
                received_at: event.received_at,
```

And the sort exists, but only on the overflow path, `src/state/ingested.rs:515-522`:
```
fn retain_most_recent(rows: &mut Vec<Interaction>) {
    if rows.len() <= MAX_LIVE_INTERACTIONS {
        return;
    }
    rows.sort_by_key(|row| row.received_at);
```

`recorded()` preserves that push order into the slice whose doc repeats the claim, `src/state/ingested.rs:531-540`:
```
    for row in rows
        .iter()
        .filter(|row| row.user_id.as_deref() == Some(user_id))
    {
        recorded
            .rows
            .entry(row.entity_id.clone())
            .or_default()
            .push(row.columns.clone());
```

First handler on the checklist that reads this slice: `src/ops/get_recommendations.rs:323`:
```
        let recorded = ingested.interactions_of(resolved.required_input.personalizing_user(user_id));
```

Test coverage of the surrounding behaviour (all order-insensitive, which is why the suite passes with the order unestablished): `tests/all/event_propagation.rs` (interaction-clause filtering and the live-catalog bound, e.g. `an_id_the_live_catalog_bound_leaves_out_is_appended_rather_than_scored` at line 1956) and `tests/all/interaction_row_columns.rs` (the columns one ingested row derives).

## Steps to Reproduce

1. Register two event trackers on one dataset group, so `store.event_trackers` holds two entries the runtime's `read()` iterates in map-key order.
2. Record an interaction for user U on tracker B first, then a LATER interaction for the same user and item on tracker A, so time order and tracker order disagree.
3. Call GetRecommendations for user U against a campaign fitted to that dataset group, which reaches `ingested::read` -> `recorded()` -> `RecordedInteractions::of`.
4. Inspect the slice `RecordedInteractions::of` returns for that item: it holds tracker A's later row before tracker B's earlier row, contradicting the "oldest first" doc at src/state/ingested.rs:145-148.
5. Note that the only code that would have ordered them, `retain_most_recent` (src/state/ingested.rs:515-522), returns early because the group holds far fewer than MAX_LIVE_INTERACTIONS rows — so the documented order is established only when the bound is exceeded.
