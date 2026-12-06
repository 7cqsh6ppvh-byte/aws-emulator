Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e9bdb54e29edc7be24872edbe14353da7d005b9c

# The shared `Checksum` header member's modelled constraints are declared twice, once per operation, against the crate's own one-module rule

_Filed: 2026-12-06T09:22:10Z_
_Operation: PutSnapshotBlock | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e9bdb54e29edc7be24872edbe14353da7d005b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`Checksum` is bound by two operations of this service (`PutSnapshotBlockRequest$Checksum` and `CompleteSnapshotRequest$Checksum`) and both of them target the SAME shape `com.amazonaws.ebs#Checksum` (`@length` 0..64, `@pattern ^[A-Za-z0-9+/=]+$`). Both operations also take the member off the request boundary with `skip_validation`, so each handler has to restate the member's constraint traits and build a member schema for the framework's validating walk.

The crate already solved exactly this problem ONCE for the sibling member `ChecksumAlgorithm` — which is in the identical position (same target shape, bound by the same two operations, `skip_validation` on both) — by declaring it in one module, `src/state/checksum_algorithm.rs`, whose module docs state the rule: "One module for the member rather than one per operation: both bind the SAME target shape, so the form and the clause it produces are the same, and a second copy could only drift from the first."

For `Checksum` that rule is not followed: the same `TraitMap` (same pattern literal, same length bounds) and the same member schema are written out twice, once in `src/ops/put_snapshot_block.rs` and once in `src/ops/complete_snapshot.rs`, with the pattern and the two length bounds spelled as bare literals in both copies (the centralised member keeps them as named constants `CHECKSUM_ALGORITHM_PATTERN`/`CHECKSUM_ALGORITHM_LENGTH`). The two copies are the drift risk the crate's own module docs describe: an edit to one operation's constraint (say the model's `@length` changing, or a widened pattern of the kind `BLOCK_TOKEN_PATTERN` documents for another member) silently leaves the other operation judging `Checksum` by the old form, so the same header value would be accepted by one operation and refused by the other.

Fix shape: declare the `Checksum` member's traits and member schema once (beside `state/checksum_algorithm.rs`, which already shows the pattern — including that the member schema may carry the TARGET shape id because "Nothing reads it — the path a clause states comes from the member name"), and have both handlers write that one schema into their own constraint walks. No response changes: both walks keep producing the framework's clause for the lower-camelled member name `checksum`, so every existing assertion holds unchanged.

## Evidence

Copy 1 — services/service-com-amazonaws-ebs-ebs/src/ops/put_snapshot_block.rs:414-419:
```
static CHECKSUM_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(PatternTrait::new("^[A-Za-z0-9+/=]+$")));
    traits.insert(Box::new(LengthTrait::new(Some(0), Some(64))));
    traits
});
```
with its member schema at put_snapshot_block.rs:431-443 (`Schema::new_member(ShapeId::from_static("com.amazonaws.ebs#PutSnapshotBlockRequest$Checksum", …), ShapeType::String, "Checksum", 0).with_traits(&CHECKSUM_TRAITS)`).

Copy 2 — services/service-com-amazonaws-ebs-ebs/src/ops/complete_snapshot.rs:330-335:
```
static CHECKSUM_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(PatternTrait::new("^[A-Za-z0-9+/=]+$")));
    traits.insert(Box::new(LengthTrait::new(Some(0), Some(64))));
    traits
});
```
with its member schema at complete_snapshot.rs:359-371 (`…"com.amazonaws.ebs#CompleteSnapshotRequest$Checksum"…`).

The rule the crate states for exactly this situation — services/service-com-amazonaws-ebs-ebs/src/state/checksum_algorithm.rs:16-18:
```
//! One module for the member rather than one per operation: both bind the SAME target
//! shape, so the form and the clause it produces are the same, and a second copy could only
//! drift from the first.
```
and the handlers themselves point at that module for the sibling member — put_snapshot_block.rs:409-410:
```
/// The third such member, `ChecksumAlgorithm`, is declared once for both
/// operations that carry it ([`crate::state::checksum_algorithm`]).
```
complete_snapshot.rs:323-326 says the same ("The fourth such member, `ChecksumAlgorithm`, is declared once for both operations that carry it").

That both `Checksum` members target one shape with one form is what `smithy_query(query="operation",operation="PutSnapshotBlock,CompleteSnapshot")` reports: `"Checksum": {"target": "Checksum", "httpHeader": "x-amz-Checksum", "length": {"min": 0, "max": 64}, "pattern": "^[A-Za-z0-9+/=]+$"}` on BOTH input shapes.

Test coverage that must stay green and unchanged: services/service-com-amazonaws-ebs-ebs/tests/all/judged_header_members_keep_their_modelled_form.rs:351-375 (a `PutSnapshotBlock` whose `Checksum` is `"not*a*checksum"` is reported with a clause at `"checksum"`), services/service-com-amazonaws-ebs-ebs/tests/all/completion_header_members_are_judged_by_their_modelled_constraints.rs:1-30,76 (the `CompleteSnapshot` `x-amz-Checksum` pattern/length rows, whose refusal carries the constraint report and no `Reason`), and services/service-com-amazonaws-ebs-ebs/tests/all/refusal_messages_fit_the_modelled_length.rs.

## Steps to Reproduce

1. Open services/service-com-amazonaws-ebs-ebs/src/ops/put_snapshot_block.rs at lines 406-443 and read `CHECKSUM_TRAITS` / `CHECKSUM_SCHEMA`.
2. Open services/service-com-amazonaws-ebs-ebs/src/ops/complete_snapshot.rs at lines 319-371 and read `CHECKSUM_TRAITS` / `CHECKSUM_SCHEMA`: the trait map is byte-for-byte the same rule, with the pattern and both length bounds spelled out a second time.
3. Open services/service-com-amazonaws-ebs-ebs/src/state/checksum_algorithm.rs and read the module docs (lines 1-21) plus `CHECKSUM_ALGORITHM_LENGTH`/`CHECKSUM_ALGORITHM_PATTERN` (lines 30-37): the sibling member in the identical position is declared once there, and the docs state that a second copy of such a member "could only drift from the first".
4. Confirm from `smithy_query(query="operation", operation="PutSnapshotBlock,CompleteSnapshot")` that both `Checksum` members target `com.amazonaws.ebs#Checksum` with the same `@length` 0..64 and `@pattern ^[A-Za-z0-9+/=]+$`, so the two copies encode one rule.
5. Change the pattern or a length bound in only one of the two copies and observe that the two operations would then judge the same `x-amz-Checksum` value differently, with nothing in the crate tying them together.
