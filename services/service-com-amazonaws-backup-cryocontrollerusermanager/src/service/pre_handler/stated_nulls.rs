// SPDX-License-Identifier: CC0-1.0

//! A member a request STATES WITH NULL, which is a member it does not state.
//!
//! # The rule this module implements
//!
//! A JSON body naming a member with `null` carries no value for it: AWS Backup reads such a
//! request as one that left the member unstated, and refuses it for the member's ABSENCE —
//! the sentences it words those refusals with say so in as many words ("… is null") — rather
//! than for anything about a value, because there is no value to judge. The framework's codec
//! reads it the other way: a scalar member is read by its own leaf reader, which takes the
//! null token for a value of the wrong type and fails the whole read
//! (`vendor/smithy-schema-server`'s JSON deserializer), so no member is built and no
//! violation names one. A request stating a required member with null therefore reaches the
//! operation's own pre-boundary decision with NOTHING to decide on
//! ([`super::PreHandlerGate`], whose collecting walk reports an empty list for a body the
//! codec could not read at all), and is answered by the framework instead of by the condition
//! that member states.
//!
//! [`with_nulls_unstated`] closes that gap by UNSTATING those members: the request is rebuilt
//! without the members its body states as null, and the gate reads that request. Nothing here
//! decides whether a member is required, what its absence means or how it is worded — the
//! rebuilt request goes through the same deserializer and the same constraint walk as any
//! other, so a member the model requires is reported absent by the framework's own machinery
//! and answered by the operation's own decision, and one the model does not require is simply
//! unset, which is what a null states for it.
//!
//! # What it does not touch
//!
//! The members of the REQUEST are unstated, and nothing deeper: a null inside a nested
//! structure is left exactly as the caller sent it, so the framework answers it as it does
//! today. The decisions this service words its pre-boundary refusals from read the request's
//! own members (`crate::ops::start_copy_job::refused_at_the_boundary` and its siblings), so
//! that is the depth the rule is applied at.
//!
//! A body that is not a JSON object, one no member of which is stated null, and a request
//! whose body cannot be replayed are all handed on unchanged, so this module can only ever
//! remove a null.

use aws_smithy_runtime_api::http::Request as RtRequest;
use aws_smithy_types::body::SdkBody;

/// The token a body states a member with nothing by. A body that does not carry it states no
/// member as null, so it is handed on without being read as a document at all — the ordinary
/// request, which every gated call pays for.
const NULL_TOKEN: &[u8] = b"null";

/// `req` with every member its body states as JSON `null` removed, or `None` when it states
/// none — in which case the request is read exactly as it arrived.
pub(super) fn with_nulls_unstated(req: &RtRequest) -> Option<RtRequest> {
    let stated = req.body().bytes()?;
    if !stated.windows(NULL_TOKEN.len()).any(|at| at == NULL_TOKEN) {
        return None;
    }
    let mut members: ::serde_json::Map<String, ::serde_json::Value> =
        ::serde_json::from_slice(stated).ok()?;
    let stated_count = members.len();
    members.retain(|_, value| !value.is_null());
    if members.len() == stated_count {
        return None;
    }
    let mut rebuilt = req.try_clone()?;
    let body = ::serde_json::Value::Object(members).to_string();
    // The declared length belongs to the body it declares, so a request carrying one carries
    // the rebuilt body's length.
    if rebuilt.headers().get("content-length").is_some() {
        rebuilt
            .headers_mut()
            .insert("content-length", body.len().to_string());
    }
    *rebuilt.body_mut() = SdkBody::from(body);
    Some(rebuilt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One request carrying `body` as its JSON payload, as the gate is handed it.
    fn request(body: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::from(body.to_string()));
        req.headers_mut()
            .insert("content-length", body.len().to_string());
        req
    }

    /// The body of `req` as text.
    fn body_of(req: &RtRequest) -> String {
        String::from_utf8(req.body().bytes().expect("a replayable body").to_vec())
            .expect("a UTF-8 body")
    }

    /// RULE: a member stated with null is removed from the request, and every member stated
    /// with a value is kept exactly as sent.
    #[test]
    fn a_member_stated_with_null_is_removed_and_the_rest_are_kept() {
        // (case, the body as sent, the members the rebuilt body states)
        let rows: Vec<(&str, &str, Option<Vec<&str>>)> = vec![
            (
                "one member stated null",
                r#"{"RecoveryPointArn":null,"SourceBackupVaultName":"v"}"#,
                Some(vec!["SourceBackupVaultName"]),
            ),
            (
                "every member stated null",
                r#"{"RecoveryPointArn":null,"IamRoleArn":null}"#,
                Some(vec![]),
            ),
            (
                "a null beside a nested structure",
                r#"{"IamRoleArn":null,"Lifecycle":{"DeleteAfterDays":1}}"#,
                Some(vec!["Lifecycle"]),
            ),
            (
                "no member stated null",
                r#"{"RecoveryPointArn":"a","SourceBackupVaultName":"v"}"#,
                None,
            ),
            ("an empty body", "{}", None),
            (
                "a value whose text carries the token",
                r#"{"SourceBackupVaultName":"null-vault","IamRoleArn":"a"}"#,
                None,
            ),
            (
                "a null nested one level deep",
                r#"{"Lifecycle":{"DeleteAfterDays":null}}"#,
                None,
            ),
            ("a body that is not an object", r#"["RecoveryPointArn"]"#, None),
            ("a body that is not JSON at all", "not-json", None),
        ];

        for (case, sent, expected) in rows {
            let rebuilt = with_nulls_unstated(&request(sent));
            match expected {
                None => assert!(
                    rebuilt.is_none(),
                    "case {case:?}: expected the request to be read as it arrived, got {:?}",
                    rebuilt.as_ref().map(body_of)
                ),
                Some(members) => {
                    let rebuilt = rebuilt.unwrap_or_else(|| {
                        panic!("case {case:?}: expected the request to be rebuilt")
                    });
                    let body = body_of(&rebuilt);
                    let stated: ::serde_json::Map<String, ::serde_json::Value> =
                        ::serde_json::from_str(&body).expect("a JSON object body");
                    assert_eq!(
                        stated.keys().map(String::as_str).collect::<Vec<_>>(),
                        members,
                        "case {case:?}: expected the members stated with a value, got {body}"
                    );
                    assert_eq!(
                        rebuilt.headers().get("content-length"),
                        Some(body.len().to_string().as_str()),
                        "case {case:?}: expected the rebuilt body's own length, got {body}"
                    );
                }
            }
        }
    }
}
