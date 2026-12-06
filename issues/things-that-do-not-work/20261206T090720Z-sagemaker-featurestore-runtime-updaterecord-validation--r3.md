Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 78d4d2749fb914d46a17082990a087c599026579

# UpdateRecord skips the undefined-feature-name schema rule every other write of this crate applies, so a stray column is merged into the stored record

_Filed: 2026-12-06T09:07:20Z_
_Operation: UpdateRecord | Class: validation_

> _Note: this issue was identified against the code base at commit `78d4d2749fb914d46a17082990a087c599026579`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateRecord` holds the features it posts against only TWO of the three schema rules this crate states for a posted record: it calls `crate::state::unparseable_value` and `crate::state::scalar_member_refusal`, but never the rule that every feature a write names must be one the feature group's recorded `FeatureDefinitions` declare (`record_schema::undefined_features`, applied by `crate::state::prepare_record`, which is the path `PutRecord` and every `BatchWriteRecord` entry commit through).

Consequence: an `UpdateRecord` naming a feature the group's schema does not declare is answered 200 and the stray feature is APPENDED to the stored record (update_record.rs:488-500 pushes any posted name the record does not carry yet). The identical feature name posted through `PutRecord`/`BatchWriteRecord` on the same group is refused 400 with "Provided values for Feature(s) contain invalid entries which don't exist in FeatureGroup [<group>]". After the update the crate also contradicts itself on the READ side: `GetRecord` with no `FeatureNames` serves the undeclared column, while `GetRecord`/`BatchGetRecord` naming that same column is refused by `crate::state::projection_refusal` with "Provided FeatureName(s) [...] doesn't exist in FeatureGroup" — i.e. the store now holds a column the service insists does not exist.

This is not a new feature: the helper already exists in this crate, two sibling write paths call it, and the handler's own doc claims a partial update is refused exactly as a whole-record write of the same value is.

## Evidence

The rule, and the claim that every per-record write answers it — services/.../src/state/record_schema.rs:15-22:
```
//! The three refusals a record's own shape earns are reported PER RECORD — the
//! single-record writer answers each as its modelled `ValidationError`, and a batch reports
//! it as that one entry's failure while the rest of the batch is written:
...
//! * a record naming a feature the group does not declare ([`undefined_features`]), which
//!   belongs to no column of the group it is written to;
```

The check itself — services/.../src/state/record_schema.rs:206-213:
```
    let declared = definition.features_by_name();
    if !declared.is_empty()
        && record
            .iter()
            .any(|posted| !declared.contains_key(posted.feature_name.as_str()))
    {
        return Some(undefined_features(&definition.name));
    }
```
reached by the whole-record write path — services/.../src/state.rs:650-652:
```
    if let Some(message) = record_schema::whole_record_refusal(definition, record, &held) {
        return Err(message);
    }
```
(`prepare_record` is called by put_record.rs:258-260 and batch_write_record.rs:312-313.)

The crate states the read-side rule is the counterpart of this WRITE rule — services/.../src/state.rs:1273-1275:
```
/// the rule a WRITE holds a posted record's names to
/// ([`record_schema::undefined_features`]), read from the same recorded schema.
```

UpdateRecord calls only the other two rules — services/.../src/ops/update_record.rs:319-324:
```
        if let Some(message) = crate::state::unparseable_value(&definition, &input.features) {
            return Err(validation(message));
        }
        if let Some(message) = crate::state::scalar_member_refusal(&definition, &posted_features) {
            return Err(validation(message));
        }
```
and then appends any unknown name — services/.../src/ops/update_record.rs:490-499:
```
                match updated
                    .features
                    .iter_mut()
                    .find(|held| held.feature_name == value.feature_name)
                {
                    Some(held) => *held = value,
                    None => {
                        updated.features.push(value);
                    }
                }
```

Test coverage: the batch/whole-record side of this rule IS pinned — tests/all/batch_write_record_schema_validation.rs:403-413:
```
        (
            "a feature the schema does not declare, beside sound values",
            GROUP,
            json!([... feature("colour", "teal")]),
            "D1",
            undefined_features(GROUP),
        ),
```
while the UpdateRecord table in the SAME file (tests/all/batch_write_record_schema_validation.rs:1006-1051, `a_partial_update_is_read_by_the_same_value_rules_as_a_whole_record_write`) carries no undeclared-name row at all, and the two UpdateRecord suites (tests/all/update_record_semantics.rs:77 `feature_definitions: Vec::new()`, tests/all/update_record_partial_update.rs:85 `feature_definitions: Vec::new()`) use groups with NO recorded schema, where the check is a no-op by construction — so nothing pins today's behaviour.

## Steps to Reproduce

1. Register a feature group `G` in the shared FeatureGroupDirectory with RecordIdentifierFeatureName=`customer_id`, EventTimeFeatureName=`seen_at` and a NON-empty FeatureDefinitions list that declares only `customer_id`, `seen_at` and `label` (online store enabled).
2. PUT /FeatureGroup/G with Record=[customer_id="U1", seen_at=<iso8601>, label="gold"] — served 200.
3. PUT /FeatureGroup/G with Record=[customer_id="U1", seen_at=<iso8601>, colour="teal"] — refused 400 ValidationError "Provided values for Feature(s) contain invalid entries which don't exist in FeatureGroup [G]." (the rule under test).
4. POST /FeatureGroup/G/Record with RecordIdentifierValueAsString="U1", Features=[{FeatureName:"colour", ValueAsString:"teal"}] — the emulator answers 200 and merges `colour` into the stored record, where the whole-record write of the same name was refused.
5. GET /FeatureGroup/G?RecordIdentifierValueAsString=U1 — the served Record now carries `colour`.
6. GET /FeatureGroup/G?RecordIdentifierValueAsString=U1&FeatureName=colour — refused 400 "Validation Error: Provided FeatureName(s) [colour] doesn't exist in FeatureGroup [G].", contradicting the record the previous step served.
