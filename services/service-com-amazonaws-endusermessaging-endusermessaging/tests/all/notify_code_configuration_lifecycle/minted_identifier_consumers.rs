// SPDX-License-Identifier: CC0-1.0

//! What a minted `notifyCodeConfigurationId` is good FOR: every operation of this
//! service that takes one accepts it unchanged, for the whole life of the resource.
//!
//! RULE: a system-generated notify-code-configuration identifier is an OPAQUE token of
//! this service's own minting — the model pins no concrete form for it
//! (`smithy_query(query="doc",shape="NotifyCodeConfigurationId")`: "Identifiers are
//! opaque tokens; clients must not assume a specific length or format"), only the shape
//! it has to satisfy (`@length(1..64)`, `^[A-Za-z0-9_-]+$`) — and what makes such a
//! token an identifier is that it IDENTIFIES: the token the create reports is the one
//! every later call names the resource by, both as the bare id and inside the
//! `notify-code-configuration/<id>` field of the ARN that embeds it unchanged, and it
//! stays that resource's identity across a read, a mutation, a tag write, a passcode
//! send and its deletion — in whatever Region the create was signed for. Nothing in it
//! is derived from the request, so two configurations created from the same body carry
//! different identifiers.
//!
//! The sibling `minted_identifier` suite pins the FORM of the token (the bare form this
//! API's own `CreateNotifyCodeConfiguration` example writes, its uniqueness and its
//! unpredictability); this one pins that every consumer of such a token — the
//! `NotifyCodeConfigurationIdOrArn` members of `GetNotifyCodeConfiguration`,
//! `UpdateNotifyCodeConfiguration`, `DeleteNotifyCodeConfiguration` and
//! `SendNotifyCodeVerification`, and the `resourceArn` of `TagResource`,
//! `ListTagsForResource` and `UntagResource` — takes it as it was minted.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch` (this suite's parent
//! harness), so the identifiers asserted on are the ones a real SDK client is handed.
//! The table spans what the rule generalises over: the rows differ in the Region the
//! create is signed for, in the name, in which optional members the create body carries
//! (passcode policy, channel parameters, tags, an idempotency token), and in whether
//! deletion protection has to be turned off through the identifier before the resource
//! can be deleted.

use serde_json::{json, Value};

use super::{Emulator, Reply, ACCOUNT_ID, CONFIGURATION_TYPE, SIGNING_NAME};

/// `NotifyCodeConfigurationId`'s modelled length
/// (`smithy_query(query="shape",shape="NotifyCodeConfigurationId")`: `@length(1..64)`).
const ID_LENGTH: std::ops::RangeInclusive<usize> = 1..=64;

/// `AmazonResourceName`'s modelled length
/// (`smithy_query(query="shape",shape="AmazonResourceName")`: `@length(20..256)`), which
/// is the shape `notifyCodeConfigurationArn` targets.
const ARN_LENGTH: std::ops::RangeInclusive<usize> = 20..=256;

/// One row of the table: a create body, the Region it is signed for, and whether the
/// configuration it asks for starts out protected from deletion.
struct Case {
    case: &'static str,
    region: &'static str,
    body: Value,
    /// True when the create body turns deletion protection ON, so the delete at the end
    /// of the row has to be unlocked through the identifier first.
    protected: bool,
}

/// The rows span the Region of the create, the name, the optional members the body
/// carries and the deletion-protection state the identifier has to carry the resource
/// through. The names are all forms `NotifyCodeConfigurationName`'s modelled
/// `^[A-Za-z0-9_ -]*[A-Za-z0-9_-][A-Za-z0-9_ -]*$` accepts.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a bare create in the default Region",
            region: "us-east-1",
            body: json!({ "notifyCodeConfigurationName": "a" }),
            protected: false,
        },
        Case {
            case: "a policy and a name at the modelled maximum, in another Region",
            region: "us-west-2",
            body: json!({
                "notifyCodeConfigurationName": "N".repeat(64),
                "codeConfigurationParameters": { "codeType": "NUMERIC", "codeLength": 8 },
            }),
            protected: false,
        },
        Case {
            case: "channel parameters and tags, in a third Region",
            region: "eu-west-1",
            body: json!({
                "notifyCodeConfigurationName": "My_Code configuration-1",
                "channelParameters": { "text": { "inlineTemplateBody": "Your code is {{code}}" } },
                "tags": [{ "key": "team", "value": "messaging" }],
            }),
            protected: false,
        },
        Case {
            case: "a protected configuration created with an idempotency token",
            region: "ap-southeast-2",
            body: json!({
                "notifyCodeConfigurationName": "protected-0",
                "deletionProtectionEnabled": true,
                "clientToken": "consumers-token-0",
            }),
            protected: true,
        },
    ]
}

/// `TagResource` on a `resourceArn`. That member is a NON-greedy `@httpLabel`, so the
/// ARN travels percent-encoded as one path segment, the way an SDK client sends it.
async fn tag(em: &Emulator, resource_arn: &str, key: &str, value: &str) -> Reply {
    em.call(
        "POST",
        &format!(
            "/v1/tags/{}",
            crate::brand_profile_default_attributes::path_label(resource_arn)
        ),
        Some(json!({ "tags": [{ "key": key, "value": value }] })),
    )
    .await
}

/// `ListTagsForResource` on a `resourceArn`.
async fn list_tags(em: &Emulator, resource_arn: &str) -> Reply {
    em.call(
        "GET",
        &format!(
            "/v1/tags/{}",
            crate::brand_profile_default_attributes::path_label(resource_arn)
        ),
        None,
    )
    .await
}

/// `UntagResource` on a `resourceArn`. `tagKeys` is an `@httpQuery` list, so the key
/// travels as a repetition of that parameter.
async fn untag(em: &Emulator, resource_arn: &str, key: &str) -> Reply {
    em.call(
        "DELETE",
        &format!(
            "/v1/tags/{}?tagKeys={key}",
            crate::brand_profile_default_attributes::path_label(resource_arn)
        ),
        None,
    )
    .await
}

/// `SendNotifyCodeVerification` naming the configuration by `identifier` — either form
/// of it — and delivering to `destination`. The send carries its own channel parameters
/// so the row's subject is the identifier it resolves, not the channel it renders.
async fn send(em: &Emulator, identifier: &str, destination: &str) -> Reply {
    em.call(
        "POST",
        "/v1/notify-code-verifications/send",
        Some(json!({
            "channel": "TEXT",
            "destinationIdentity": destination,
            "originationIdentity": "+12065550199",
            "notifyCodeConfiguration": identifier,
            "overrideChannelParameters": {
                "text": { "inlineTemplateBody": "Your code is {{code}}" }
            },
        })),
    )
    .await
}

/// Assert `id` is inside the shape the model declares for a bare identifier.
fn assert_modelled_identifier(case: &str, id: &str) {
    assert!(
        ID_LENGTH.contains(&id.len()),
        "case {case:?}: expected an id inside the modelled length {ID_LENGTH:?}, got \
         {id:?} ({} characters)",
        id.len()
    );
    assert!(
        id.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'),
        "case {case:?}: expected an id inside the modelled ^[A-Za-z0-9_-]+$ pattern, got \
         {id:?}"
    );
}

/// Assert `arn` is this service's ARN for `id` in `region`, inside the shape the model
/// declares for an ARN: the identifier travels in the resource field UNCHANGED.
fn assert_modelled_arn(case: &str, arn: &str, region: &str, id: &str) {
    assert_eq!(
        arn,
        format!("arn:aws:{SIGNING_NAME}:{region}:{ACCOUNT_ID}:{CONFIGURATION_TYPE}/{id}"),
        "case {case:?}: the ARN must embed the minted id under this service's resource \
         segment for the Region the request was signed for, got {arn:?}"
    );
    assert!(
        ARN_LENGTH.contains(&arn.len()),
        "case {case:?}: expected an ARN inside the modelled length {ARN_LENGTH:?}, got \
         {arn:?} ({} characters)",
        arn.len()
    );
    assert!(
        arn.strip_prefix("arn:").is_some_and(|rest| rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "_:/-".contains(ch))),
        "case {case:?}: expected an ARN inside the modelled ^arn:[A-Za-z0-9_:/-]+$ \
         pattern, got {arn:?}"
    );
}

/// The identity a response reports for the configuration it carries.
fn reported_identity(case: &str, reply: &Reply) -> (String, String) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the call must be served, got {} / {:?}",
        reply.status, reply.body
    );
    (
        reply.string("notifyCodeConfigurationId"),
        reply.string("notifyCodeConfigurationArn"),
    )
}

#[tokio::test]
async fn every_operation_that_takes_an_identifier_accepts_the_minted_one_unchanged() {
    let mut minted: Vec<(&str, String)> = Vec::new();

    for (index, case) in cases().into_iter().enumerate() {
        let em = Emulator::in_region(case.region);
        let created = em.create(case.body).await;
        let (id, arn) = reported_identity(case.case, &created);
        assert_modelled_identifier(case.case, &id);
        assert_modelled_arn(case.case, &arn, case.region, &id);

        // Both forms of the identifier reach the one resource, and every read of it
        // reports the same identity back.
        for (form, identifier) in [("the bare id", &id), ("the ARN", &arn)] {
            let read = em.get(identifier).await;
            let (read_id, read_arn) = reported_identity(case.case, &read);
            assert_eq!(
                (read_id.as_str(), read_arn.as_str()),
                (id.as_str(), arn.as_str()),
                "case {:?} by {form}: a read must report the identity the create minted, \
                 got {:?}",
                case.case,
                read.body
            );
        }

        // A protected configuration is REACHED by its minted identifier and refused on
        // its state: the identifier resolved the resource, so the answer is the
        // deletion-protection conflict rather than anything about the value.
        if case.protected {
            let refused = em.delete(&id).await;
            assert_eq!(
                refused.status, 409,
                "case {:?}: a protected configuration its identifier resolves is refused \
                 on its state, got {} / {:?}",
                case.case, refused.status, refused.body
            );
            assert_eq!(
                refused.error.as_deref(),
                Some("ConflictException"),
                "case {:?}: expected the deletion-protection conflict, got {:?} / {:?}",
                case.case,
                refused.error,
                refused.body
            );
            let still_there = em.get(&id).await;
            assert_eq!(
                still_there.status, 200,
                "case {:?}: a refused delete leaves the configuration its identifier \
                 names readable, got {} / {:?}",
                case.case, still_there.status, still_there.body
            );
        }

        // A mutation addressed by either form keeps that identity: the identifier names
        // the resource, it is not a property the update rewrites. The protected row is
        // unlocked here, through its own identifier.
        let updates: [(&str, &String, Value); 2] = [
            (
                "the bare id",
                &id,
                json!({ "codeConfigurationParameters": { "codeLength": 6 } }),
            ),
            (
                "the ARN",
                &arn,
                json!({ "deletionProtectionEnabled": false }),
            ),
        ];
        for (form, identifier, body) in updates {
            let updated = em.update(identifier, body).await;
            let (updated_id, updated_arn) = reported_identity(case.case, &updated);
            assert_eq!(
                (updated_id.as_str(), updated_arn.as_str()),
                (id.as_str(), arn.as_str()),
                "case {:?} updated by {form}: a mutation must not move the identity, got \
                 {:?}",
                case.case,
                updated.body
            );
        }

        // The ARN that embeds the identifier is what the tag operations address the
        // resource by, so a write through it is reported by a read through it.
        let written = tag(&em, &arn, "stage", "test").await;
        assert_eq!(
            written.status, 200,
            "case {:?}: a tag write must reach the configuration its ARN names, got {} / {:?}",
            case.case, written.status, written.body
        );
        let listed = list_tags(&em, &arn).await;
        assert_eq!(
            listed.status, 200,
            "case {:?}: a tag read must reach the configuration its ARN names, got {} / {:?}",
            case.case, listed.status, listed.body
        );
        assert!(
            listed.body["tags"]
                .as_array()
                .is_some_and(|tags| tags.contains(&json!({ "key": "stage", "value": "test" }))),
            "case {:?}: the tag written through the minted ARN must be reported back, got {:?}",
            case.case,
            listed.body
        );
        let removed = untag(&em, &arn, "stage").await;
        assert_eq!(
            removed.status, 200,
            "case {:?}: a tag removal must reach the configuration its ARN names, got {} / {:?}",
            case.case, removed.status, removed.body
        );

        // A passcode send resolves the policy by either form of the identifier. Each
        // send names its own destination, so no send waits on another's verification.
        for (offset, (form, identifier)) in [("the bare id", &id), ("the ARN", &arn)]
            .into_iter()
            .enumerate()
        {
            let destination = format!("+1206555{:02}{:02}", index, offset);
            let sent = send(&em, identifier, &destination).await;
            assert_eq!(
                sent.status, 200,
                "case {:?} sending by {form}: the minted identifier must resolve the \
                 configuration a send names, got {} / {:?}",
                case.case, sent.status, sent.body
            );
            for member in ["verificationId", "messageId"] {
                assert!(
                    sent.body[member].is_string(),
                    "case {:?} sending by {form}: the send must report {member}, got {:?}",
                    case.case,
                    sent.body
                );
            }
        }
        // The identifier addresses the delete, and survives its resource: afterwards it
        // is still a WELL-FORMED identifier that names nothing, so the read that follows
        // is a missing resource (404) rather than a refusal about the value's form.
        let deleted = em.delete(&id).await;
        assert_eq!(
            deleted.status, 200,
            "case {:?}: the minted identifier must address the delete, got {} / {:?}",
            case.case, deleted.status, deleted.body
        );
        for (form, identifier) in [("the bare id", &id), ("the ARN", &arn)] {
            let gone = em.get(identifier).await;
            assert_eq!(
                gone.status, 404,
                "case {:?} by {form}: a deleted configuration must be reported missing, \
                 got {} / {:?}",
                case.case, gone.status, gone.body
            );
            assert_eq!(
                gone.error.as_deref(),
                Some("ResourceNotFoundException"),
                "case {:?} by {form}: an identifier this service minted is well formed \
                 whether or not it still names a resource, got {:?} / {:?}",
                case.case,
                gone.error,
                gone.body
            );
            assert_eq!(
                gone.top("resourceId"),
                *identifier,
                "case {:?} by {form}: the refusal must name the identifier the request \
                 gave, got {:?}",
                case.case,
                gone.body
            );
        }

        minted.push((case.case, id));
    }

    // Nothing in a minted identifier comes from the request, so no two rows — including
    // the two whose bodies differ only in their optional members — share one.
    for (index, (case, id)) in minted.iter().enumerate() {
        for (other_case, other) in minted.iter().skip(index + 1) {
            assert_ne!(
                id, other,
                "case {case:?} and {other_case:?}: two configurations must never share an \
                 identifier, got {id:?} twice"
            );
        }
    }
}
