// SPDX-License-Identifier: CC0-1.0

//! The document an ACCEPTED update is acknowledged with — what `UpdateThingShadow`
//! answers and what the shadow's `…/update/accepted` topic carries.
//!
//! An acknowledgement reports the UPDATE, not the shadow: it carries the sections the
//! request wrote, each leaf exactly as the request stated it — a `null` the caller wrote
//! to retract a key or a whole section included — mirrored leaf for leaf in `metadata`
//! with the instant the write was accepted, beside the version the write consumed, that
//! instant as `timestamp`, and the `state.delta` DERIVED from the merged document the
//! write left behind.
//!
//! That is why it is not [`super::Shadow::document`], the STORED document every later
//! READER answers from: the stored document is the accumulated merge, so a key the update
//! retracted is simply absent from it, and a section it retracted has no metadata there at
//! all. An acknowledgement that reported the merge instead would tell the caller nothing
//! about what its own request did — and would say a retracted attribute was never written,
//! when it was the write that retracted it.

use ::serde_json::{Map, Value};

/// The section names an update may write, in the order a document carries them.
const SECTIONS: [&str; 2] = ["desired", "reported"];

/// Build the acknowledgement of one accepted update.
///
/// `desired` and `reported` are the request's own `state` nodes, passed exactly as the
/// request stated them (`None` for a section it did not write at all); `delta` is the
/// merged document's outstanding desired state ([`super::Shadow::delta`]), which is the
/// one part of the acknowledgement that cannot be read off the request.
pub fn acknowledgement_document(
    desired: Option<&Value>,
    reported: Option<&Value>,
    delta: Option<Value>,
    version: i64,
    timestamp_secs: i64,
) -> Value {
    let mut state = Map::new();
    let mut metadata = Map::new();
    for (name, section) in SECTIONS.into_iter().zip([desired, reported]) {
        let Some(section) = section else { continue };
        state.insert(name.to_string(), section.clone());
        metadata.insert(
            name.to_string(),
            super::metadata_for(section, timestamp_secs),
        );
    }
    // `delta` is derived from the two merged sections, so it is state without metadata of
    // its own, exactly as in the stored document.
    if let Some(delta) = delta {
        state.insert("delta".to_string(), delta);
    }
    let mut document = Map::new();
    document.insert("state".to_string(), Value::Object(state));
    document.insert("metadata".to_string(), Value::Object(metadata));
    document.insert("version".to_string(), Value::from(version));
    document.insert("timestamp".to_string(), Value::from(timestamp_secs));
    Value::Object(document)
}

#[cfg(test)]
mod tests {
    use ::serde_json::json;

    use super::*;

    /// One row: the sections a request stated, and the `state` and `metadata` nodes its
    /// acknowledgement must carry.
    struct Row {
        case: &'static str,
        desired: Option<Value>,
        reported: Option<Value>,
        state: Value,
        metadata: Value,
    }

    /// RULE: the acknowledgement carries the sections the request wrote, as it wrote
    /// them, mirrored leaf for leaf in `metadata` at the accepted instant.
    ///
    /// The rows span what the rule generalises over: which sections the request wrote,
    /// the value's JSON form (scalar, nested object, array), and the `null` a caller
    /// writes to retract one key, every key of a section, or a whole section.
    #[test]
    fn the_acknowledgement_reports_the_update_the_request_stated() {
        let timestamp = 1_700_000_000_i64;
        let leaf = json!({"timestamp": timestamp});
        let rows = vec![
            Row {
                case: "one reported scalar",
                desired: None,
                reported: Some(json!({"temp": 21})),
                state: json!({"reported": {"temp": 21}}),
                metadata: json!({"reported": {"temp": leaf}}),
            },
            Row {
                case: "a nested desired object",
                desired: Some(json!({"cfg": {"channel": "beta", "retries": 3}})),
                reported: None,
                state: json!({"desired": {"cfg": {"channel": "beta", "retries": 3}}}),
                metadata: json!({"desired": {"cfg": {"channel": leaf, "retries": leaf}}}),
            },
            Row {
                case: "an array value, mirrored entry by entry",
                desired: None,
                reported: Some(json!({"zones": [1, 2]})),
                state: json!({"reported": {"zones": [1, 2]}}),
                metadata: json!({"reported": {"zones": [leaf, leaf]}}),
            },
            Row {
                case: "both sections in one update",
                desired: Some(json!({"position": "open"})),
                reported: Some(json!({"position": "shut"})),
                state: json!({"desired": {"position": "open"}, "reported": {"position": "shut"}}),
                metadata: json!({
                    "desired": {"position": leaf},
                    "reported": {"position": leaf},
                }),
            },
            Row {
                case: "a null leaf retracting one key",
                desired: Some(json!({"mode": null, "kept": 1})),
                reported: None,
                state: json!({"desired": {"mode": null, "kept": 1}}),
                metadata: json!({"desired": {"mode": leaf, "kept": leaf}}),
            },
            Row {
                case: "a null leaf deep in the tree",
                desired: None,
                reported: Some(json!({"cfg": {"stale": null}})),
                state: json!({"reported": {"cfg": {"stale": null}}}),
                metadata: json!({"reported": {"cfg": {"stale": leaf}}}),
            },
            Row {
                case: "a null section retracting the whole section",
                desired: Some(Value::Null),
                reported: None,
                state: json!({"desired": null}),
                metadata: json!({"desired": leaf}),
            },
            Row {
                case: "both sections retracted at once",
                desired: Some(Value::Null),
                reported: Some(Value::Null),
                state: json!({"desired": null, "reported": null}),
                metadata: json!({"desired": leaf, "reported": leaf}),
            },
        ];

        for row in &rows {
            let case = row.case;
            let document = acknowledgement_document(
                row.desired.as_ref(),
                row.reported.as_ref(),
                None,
                7,
                timestamp,
            );
            assert_eq!(
                document.get("state"),
                Some(&row.state),
                "case {case:?}: expected the state {}, got {document}",
                row.state
            );
            assert_eq!(
                document.get("metadata"),
                Some(&row.metadata),
                "case {case:?}: expected the metadata {}, got {document}",
                row.metadata
            );
            assert_eq!(
                document.get("version"),
                Some(&json!(7)),
                "case {case:?}: expected the version the write consumed, got {document}"
            );
            assert_eq!(
                document.get("timestamp"),
                Some(&json!(timestamp)),
                "case {case:?}: expected the accepted instant, got {document}"
            );
        }
    }

    /// RULE: the derived delta is state the acknowledgement carries without metadata of
    /// its own, and a merge with nothing outstanding carries no delta node at all.
    #[test]
    fn the_derived_delta_is_carried_as_state_without_metadata() {
        let rows: &[(&str, Option<Value>, Option<Value>)] = &[
            ("nothing outstanding", None, None),
            (
                "one outstanding leaf",
                Some(json!({"mode": "auto"})),
                Some(json!({"mode": "auto"})),
            ),
            (
                "an outstanding subtree",
                Some(json!({"cfg": {"b": 5}})),
                Some(json!({"cfg": {"b": 5}})),
            ),
        ];
        for (case, delta, expected) in rows {
            let document = acknowledgement_document(
                Some(&json!({"mode": "auto"})),
                None,
                delta.clone(),
                1,
                12,
            );
            assert_eq!(
                document.pointer("/state/delta"),
                expected.as_ref(),
                "case {case:?}: expected the delta {expected:?}, got {document}"
            );
            assert_eq!(
                document.pointer("/metadata/delta"),
                None,
                "case {case:?}: the delta is derived and carries no metadata, got {document}"
            );
        }
    }
}
