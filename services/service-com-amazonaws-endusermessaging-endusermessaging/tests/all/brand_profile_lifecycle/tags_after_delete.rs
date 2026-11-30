// SPDX-License-Identifier: CC0-1.0

//! The tagging surface of an ARN whose resource has been DELETED, over the wire.
//!
//! A child suite of `brand_profile_lifecycle`, which owns the tag read and the ARN
//! resolution every tagging call shares, beside `tag_writes` and `tag_removal`, which
//! own what a write and a removal do to a live resource's tags; this file owns what the
//! same three calls answer once the record the tags lived on is gone. Declared by its
//! parent, because this crate's one test target declares the suites directly under
//! `tests/all/`.
//!
//! The rules under test, each over a SET of inputs rather than one recorded request:
//!
//! * a delete takes the resource's record, and its tags with it, out of this state: an
//!   ARN of this service and scope whose resource the state no longer holds names
//!   nothing, so EVERY tagging call on it — the read, the write and the removal — is
//!   refused `ResourceNotFoundException` (404), carrying the error shape in
//!   `x-amzn-errortype` and this error class's templated sentence, whose only variable
//!   parts are the ARN's own resource-type segment and the identifier it names;
//! * the rule is about the record an ARN resolves to, so it holds for every taggable
//!   resource type of this service, for whatever tags the resource carried, and whether
//!   those tags arrived on the create or on a later `TagResource`;
//! * a delete reaches only the resource it names: a neighbour still reports its own
//!   tags, and a resource created afterwards under the same name is a new resource with
//!   a new ARN carrying only its own tags — the deleted resource's tags never come back.

use serde_json::json;

use service_com_amazonaws_endusermessaging_endusermessaging::state::{
    BRAND_PROFILE_RESOURCE_TYPE, NOTIFY_CODE_CONFIGURATION_RESOURCE_TYPE,
};

use super::tag_removal::untag;
use super::tag_writes::{listed_tags, pair, tag, tagged_configuration, tagged_profile};
use super::{sorted, Emulator, Reply};

/// A taggable resource type of this service, as a row addresses one.
///
/// The two variants are the resource types `resolve_tagged_resource` reaches, which is
/// what the rule generalises over: a tag call names its resource by ARN, so neither the
/// refusal nor the delete is one resource type's own.
#[derive(Debug, Clone, Copy)]
enum Taggable {
    BrandProfile,
    NotifyCodeConfiguration,
}

impl Taggable {
    /// The hyphenated resource-type segment this service's ARNs carry for this resource,
    /// which is also what a refusal about it reports in `resourceType`. Read off the
    /// service's own constants rather than spelled here, so a row cannot disagree with
    /// the ARNs the service mints.
    fn resource_type(self) -> &'static str {
        match self {
            Self::BrandProfile => BRAND_PROFILE_RESOURCE_TYPE,
            Self::NotifyCodeConfiguration => NOTIFY_CODE_CONFIGURATION_RESOURCE_TYPE,
        }
    }

    /// A resource of this type carrying `tags`, by the ARN its create reported.
    async fn create(self, em: &Emulator, name: &str, tags: &[(String, String)]) -> String {
        match self {
            Self::BrandProfile => tagged_profile(em, name, tags).await,
            Self::NotifyCodeConfiguration => tagged_configuration(em, name, tags).await,
        }
    }

    /// The delete of this resource type, addressing it by `reference` — either form of
    /// its identifier, since both resolve to the same record.
    async fn delete(self, em: &Emulator, reference: &str) -> Reply {
        let collection = match self {
            Self::BrandProfile => "brand-profiles",
            Self::NotifyCodeConfiguration => "notify-code-configurations",
        };
        em.call("DELETE", &format!("/v1/{collection}/{reference}"), None)
            .await
    }
}

/// The identifier the ARN names: the part of its resource field after the `/`.
fn id_of(arn: &str) -> String {
    arn.split('/')
        .next_back()
        .unwrap_or_else(|| panic!("the ARN {arn} names no resource id"))
        .to_string()
}

/// The resource-type segment of `arn`: the resource field up to its `/`, taken from the
/// text after the fifth colon so an account or Region field cannot be mistaken for it.
fn resource_type_of(arn: &str) -> String {
    let resource = arn
        .splitn(6, ':')
        .nth(5)
        .unwrap_or_else(|| panic!("the ARN {arn} carries no resource field"));
    resource
        .split('/')
        .next()
        .unwrap_or(resource)
        .to_string()
}

/// This error class's sentence for a resource of `resource_type` identified by
/// `resource_id`: the fixed template, with the type and the identifier the request's own
/// ARN named filling it.
fn not_found_message(resource_type: &str, resource_id: &str) -> String {
    format!("Resource not found - ResourceType=\"{resource_type}\" ResourceId=\"{resource_id}\"")
}

/// One row: the tags the resource carried when it was deleted, how they got there, and
/// which form of the identifier the delete was addressed by.
struct Gone {
    case: &'static str,
    /// The tags the create carried.
    created: Vec<(String, String)>,
    /// The tags a later `TagResource` wrote, if any.
    written: Vec<(String, String)>,
    /// What the resource carried just before the delete — `created` with `written`
    /// merged into it, stated rather than recomputed so a row says what it means.
    live: Vec<(String, String)>,
    /// Whether the delete names the resource by its full ARN instead of its bare id.
    by_arn: bool,
}

/// The rows span what the rule generalises over besides the resource type: how many tags
/// the record carried and where they came from — none at all, one from the create, several
/// from the create, a key added by a later write, a key whose value a later write
/// replaced, and a resource whose tags were all removed again before the delete — and
/// which form of its identifier the delete named it by.
fn rows() -> Vec<Gone> {
    vec![
        Gone {
            case: "a resource carrying no tags at all",
            created: Vec::new(),
            written: Vec::new(),
            live: Vec::new(),
            by_arn: false,
        },
        Gone {
            case: "one tag from the create",
            created: vec![pair("team", "alpha")],
            written: Vec::new(),
            live: vec![pair("team", "alpha")],
            by_arn: true,
        },
        Gone {
            case: "several tags from the create",
            created: vec![pair("team", "alpha"), pair("env", "prod"), pair("owner", "ada")],
            written: Vec::new(),
            live: vec![pair("team", "alpha"), pair("env", "prod"), pair("owner", "ada")],
            by_arn: false,
        },
        Gone {
            case: "a key a later write added",
            created: vec![pair("team", "alpha")],
            written: vec![pair("owner", "ops")],
            live: vec![pair("team", "alpha"), pair("owner", "ops")],
            by_arn: true,
        },
        Gone {
            case: "a key whose value a later write replaced",
            created: vec![pair("team", "alpha")],
            written: vec![pair("team", "beta"), pair("owner", "ops")],
            live: vec![pair("team", "beta"), pair("owner", "ops")],
            by_arn: false,
        },
        Gone {
            case: "a key at the maximum modelled key and value length",
            created: vec![pair("team", "alpha")],
            written: vec![("k".repeat(128), "v".repeat(256))],
            live: vec![pair("team", "alpha"), ("k".repeat(128), "v".repeat(256))],
            by_arn: true,
        },
    ]
}

/// The error SHAPE an `x-amzn-errortype` header names: restJson1 allows the value to
/// carry the shape's namespace before a `#` and a URI after a `/`, so the shape itself
/// is what is left once both are dropped.
fn error_shape_of(header: &str) -> &str {
    let shape = header.split('#').next_back().unwrap_or(header);
    shape.split('/').next().unwrap_or(shape)
}

/// Assert `refused` is the not-found refusal this API answers an ARN naming no stored
/// resource with: the status, the error shape on the wire, and the sentence and members
/// that report which resource was looked for.
fn assert_not_found(case: &str, resource_type: &str, resource_id: &str, refused: &Reply) {
    assert_eq!(
        refused.status, 404,
        "case {case}: an ARN whose resource is gone is ResourceNotFoundException (404), \
         got {} / {:?}",
        refused.status, refused.body
    );
    assert!(
        refused
            .error_type_header
            .as_deref()
            .is_some_and(|header| error_shape_of(header) == "ResourceNotFoundException"),
        "case {case}: the refusal must name its error shape in x-amzn-errortype, got {:?} / {:?}",
        refused.error_type_header,
        refused.body
    );
    assert_eq!(
        refused.error.as_deref(),
        Some("ResourceNotFoundException"),
        "case {case}: unexpected error shape, got {:?}",
        refused.error
    );
    assert_eq!(
        refused.member("resourceType"),
        &json!(resource_type),
        "case {case}: the refusal must report the ARN's resource type, got {:?}",
        refused.body
    );
    assert_eq!(
        refused.member("resourceId"),
        &json!(resource_id),
        "case {case}: the refusal must report the identifier the ARN names, got {:?}",
        refused.body
    );
    assert_eq!(
        refused.string("message"),
        not_found_message(resource_type, resource_id),
        "case {case}: unexpected refusal sentence, got {:?}",
        refused.body
    );
}

#[tokio::test]
async fn every_tagging_call_on_a_deleted_resource_is_not_found() {
    for kind in [Taggable::BrandProfile, Taggable::NotifyCodeConfiguration] {
        for row in rows() {
            let em = Emulator::new();
            // A second resource of the same type stands beside the doomed one, so a
            // delete that reached the tag state at large rather than this one record
            // would fail here.
            let neighbour = kind
                .create(&em, "surviving-resource", &[pair("owner", "keeper")])
                .await;
            let arn = kind.create(&em, "doomed-resource", &row.created).await;
            let id = id_of(&arn);
            let case = format!(
                "{:?} / {} / deleted by {}",
                kind,
                row.case,
                if row.by_arn { "ARN" } else { "id" }
            );
            assert_eq!(
                resource_type_of(&arn),
                kind.resource_type(),
                "case {case}: the minted ARN must carry this resource type, got {arn:?}"
            );

            if !row.written.is_empty() {
                let written = tag(&em, &arn, &row.written).await;
                assert_eq!(
                    written.status, 200,
                    "case {case}: the write must be served, got {} / {:?}",
                    written.status, written.body
                );
            }
            // The tag state exists before the delete: whatever the record carried is
            // reported, so what follows is the delete's doing and not a tag read that
            // never worked.
            assert_eq!(
                listed_tags(&em, &arn).await,
                sorted(&row.live),
                "case {case}: unexpected tags before the delete"
            );

            let reference = if row.by_arn { arn.clone() } else { id.clone() };
            let deleted = kind.delete(&em, &reference).await;
            assert_eq!(
                deleted.status, 200,
                "case {case}: the delete must be served, got {} / {:?}",
                deleted.status, deleted.body
            );

            // The record is gone, so every call that addresses it by ARN — the read, the
            // write and the removal — reports that it names nothing, and the write and
            // the removal bring no record back.
            let calls = [
                ("ListTagsForResource", em.list_tags(&arn).await),
                ("TagResource", tag(&em, &arn, &[pair("after", "delete")]).await),
                (
                    "UntagResource",
                    untag(&em, &arn, &["team".to_string()]).await,
                ),
            ];
            for (operation, refused) in &calls {
                assert_not_found(
                    &format!("{case} on {operation}"),
                    kind.resource_type(),
                    &id,
                    refused,
                );
            }
            let again = em.list_tags(&arn).await;
            assert_not_found(
                &format!("{case} on a re-read after the refused write"),
                kind.resource_type(),
                &id,
                &again,
            );

            // The neighbour kept its own tags: the delete took one record.
            assert_eq!(
                listed_tags(&em, &neighbour).await,
                vec![pair("owner", "keeper")],
                "case {case}: the surviving resource must keep its own tags"
            );

            // A resource created afterwards under the same name is a new resource: its
            // ARN differs and it carries only its own tags, so nothing of the deleted
            // record's tag state is handed to it.
            let fresh = kind
                .create(&em, "doomed-resource", &[pair("fresh", "yes")])
                .await;
            assert_ne!(
                fresh, arn,
                "case {case}: a resource created after the delete must get its own ARN"
            );
            assert_eq!(
                listed_tags(&em, &fresh).await,
                vec![pair("fresh", "yes")],
                "case {case}: the replacement must carry only its own tags"
            );
            assert_not_found(
                &format!("{case} after a replacement was created"),
                kind.resource_type(),
                &id,
                &em.list_tags(&arn).await,
            );
        }
    }
}
