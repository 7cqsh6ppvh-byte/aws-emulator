// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP probes of the sequence-store members an IDEMPOTENT create re-answers
//! with: the S3 access metadata and the propagated set-level tag keys.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rule under test: `clientToken` is `CreateSequenceStore`'s `@idempotencyToken`, so a
//! replay of one answers with the store the first call created. Everything that store's
//! create assigned — the access point its objects are reached through and the set-level tag
//! keys it propagates — is read off that one record, so the replay re-answers with the very
//! same values rather than assigning a second access point or re-deriving a key set.

use serde_json::{json, Value};

use crate::private_workflow_runs::{assert_members, emulator};
use crate::sequence_stores::{create_store, created_store_id};

/// The members a replayed create must re-answer with unchanged.
const CARRIED_OVER: &[&str] = &[
    "id",
    "arn",
    "creationTime",
    "s3Access",
    "propagatedSetLevelTags",
];

/// The table: one row per way the replayed request can differ from the first, so the rule
/// is asserted over the class. The rows vary along what the first create configured
/// (nothing, propagated keys, an access log location) and along how much of the replay's
/// body differs from it.
fn replay_rows() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "an identical replay of a bare create",
            json!({ "clientToken": "s3-access-1", "name": "replay-bare" }),
            json!({ "clientToken": "s3-access-1", "name": "replay-bare" }),
        ),
        (
            "a replay that names other propagated keys",
            json!({
                "clientToken": "s3-access-2",
                "name": "replay-propagated",
                "propagatedSetLevelTags": ["cohort", "project"],
            }),
            json!({
                "clientToken": "s3-access-2",
                "name": "replay-propagated",
                "propagatedSetLevelTags": ["something", "else", "entirely"],
            }),
        ),
        (
            "a replay that names another access log location",
            json!({
                "clientToken": "s3-access-3",
                "name": "replay-logs",
                "propagatedSetLevelTags": [],
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/first/" },
            }),
            json!({
                "clientToken": "s3-access-3",
                "name": "replay-logs",
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/second/" },
            }),
        ),
    ]
}

#[tokio::test]
async fn a_replayed_create_re_answers_with_the_stores_own_s3_access_and_propagated_keys() {
    let router = emulator();
    for (case, first, replay) in replay_rows() {
        let (status, created) = create_store(&router, &first).await;
        let id = created_store_id(case, status, &created);

        let (status, again) = create_store(&router, &replay).await;
        let replayed_id = created_store_id(case, status, &again);
        assert_eq!(
            replayed_id, id,
            "case {case:?}: a replayed clientToken must answer with the original store, got \
             {again:?}"
        );
        for member in CARRIED_OVER {
            assert_eq!(
                again.get(*member),
                created.get(*member),
                "case {case:?}: a replayed clientToken must re-answer with the original \
                 {member}, got {again:?}"
            );
        }
        // And the first create's own answer carried the store's S3 access metadata,
        // whatever it configured.
        assert!(
            created.get("s3Access").is_some(),
            "case {case:?}: expected an s3Access on the create, got {created:?}"
        );
        assert_members(
            case,
            "CreateSequenceStore",
            &json!({ "status": "ACTIVE" }),
            &again,
        );
    }
}
