// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED call of the ARN-addressed tag WRITES (`TagResource`, `UntagResource`)
//! names its error class with, in the `x-amzn-errortype` response header.
//!
//! The rule this suite pins: **a failure names, in `x-amzn-errortype`, the error class the
//! response body names in `__type` and NOTHING else — no namespace in front of it, no
//! separator and no locator of a declaring namespace behind it — so the whole value is
//! composed from the class that was served, with no part of it taken from the request or from
//! stored state.** On the generically addressed tagging surface the class so named is the
//! shared tagging frontend's own `NotFoundException` for a `resourceArn` that resolves to no
//! resource — recorded behaviour of that frontend, not a shape this model declares — and
//! which class is named is the class that was served, while the form it is named in is the
//! same for every class.
//!
//! The model declares nothing about this header (the service only `@cors`-exposes it,
//! `smithy_query(query="service_info")`), so the value is the protocol's: restJson1 resolves
//! an error shape from the text before a separator, which is why the value has to be the
//! class the body names and why nothing else — request-shaped or infrastructure-shaped — may
//! ride with it.
//!
//! `tests/all/error_type_header_form.rs` asserts the FORM over the operations, the error
//! classes and the two response layers, and `tests/all/tagging_frontend_not_found_class.rs`
//! asserts WHICH class the tagging surface is refused with. What neither states, and this
//! suite does, is the header's INDEPENDENCE of the request: one refusal class served over a
//! table of tag writes that differ in operation, HTTP method, identifier, tag payload and key
//! count carries ONE identical header value. The two recorded cases — a `TagResource` and an
//! `UntagResource` against an ARN no resource carries — are two of the table's rows.

use crate::error_type_header_form::{
    answer, create_arn, emulator, error_code, label, locator_this_wire_does_not_carry,
    shape_named_on_the_wire, ACCOUNT, REGION,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// The class the shared tagging frontend refuses an unresolved ARN with: what a `restJson1`
/// client resolves the error shape from on this surface.
const TAGGING_NOT_FOUND_CLASS: &str = "NotFoundException";

/// The class a TYPED lookup of this service answers instead, as this model declares it
/// (`smithy_query(query="shape", shape="ResourceNotFoundException")`).
const MODELLED_NOT_FOUND_CLASS: &str = "ResourceNotFoundException";

/// The class a member outside its value domain is refused with, as this model declares it
/// (`smithy_query(query="shape", shape="ValidationException")`).
const VALIDATION_CLASS: &str = "ValidationException";

/// The most tags a resource of this service may carry, so one more than this is outside the
/// domain.
const MAX_TAGS: usize = 50;

/// The widest a tag key may be, and the widest a tag value may be, as the model declares them
/// (`smithy_query(query="shape", shape="TagKey,TagValue")`: `@length` 1-128 and 0-256).
const MAX_TAG_KEY_LEN: usize = 128;
const MAX_TAG_VALUE_LEN: usize = 256;

/// A `tags` payload of `keys` distinct keys, each spelling characters the key domain allows
/// (`TagKey` `@pattern "^(?!aws:)[a-zA-Z+-=._:/]+$"`).
fn tags_of(keys: usize) -> Value {
    let mut map = Map::new();
    for index in 0..keys {
        map.insert(format!("key._/{index}"), json!("held"));
    }
    json!({ "tags": map })
}

/// One refused tag write: the operation, how it is sent, and the request-shaped text that
/// must not appear anywhere in the header it is refused with.
struct Refused {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// Text the REQUEST carries — the identifier it named and the tag keys it sent.
    sent: Vec<String>,
}

/// One failure of a KNOWN class: how it is sent, the status it carries and the class the
/// response must name.
struct Classed {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    class: &'static str,
}

#[tokio::test]
async fn every_refused_tag_write_names_one_class_and_nothing_else() {
    let router = emulator();
    let _held = create_arn(&router, "tag-write-refusal-present").await;

    // Identifiers no resource of this emulator carries, differing in the resource segment
    // they spell, their region, their account, the form and width of their resource id, and
    // whether they are an ARN at all.
    let absent_cluster = format!(
        "arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:cluster/9f6b1c2d-0000-4a4a-8b8b-0123456789ab"
    );
    let absent_snapshot =
        "arn:aws:docdb-elastic:us-east-1:210987654321:cluster-snapshot/Sim2RealProbeSnap-77"
            .to_string();
    let wide_snapshot = format!(
        "arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:cluster-snapshot/{}",
        "q".repeat(200)
    );
    let not_an_arn = "zzz-not-an-arn-zzz".to_string();
    let widest_key = "k".repeat(MAX_TAG_KEY_LEN);

    // The rows differ along the operation, the HTTP method, the identifier, the tag payload
    // and how many keys the request names.
    let refusals: Vec<Refused> = vec![
        Refused {
            case: "TagResource, one tag, a cluster ARN",
            method: "POST",
            path: format!("/tags/{}", label(&absent_cluster)),
            body: Some(json!({"tags": {"Project": "lionfish"}})),
            sent: vec![absent_cluster.clone(), "Project".to_string()],
        },
        Refused {
            case: "TagResource, several tags, a snapshot ARN in another account and region",
            method: "POST",
            path: format!("/tags/{}", label(&absent_snapshot)),
            body: Some(json!({
                "tags": {"Owner": "crew", "Stage": "probe", "zz-cohort-9": "late"}
            })),
            sent: vec![
                absent_snapshot.clone(),
                "zz-cohort-9".to_string(),
                "late".to_string(),
            ],
        },
        Refused {
            case: "TagResource, a value at the top of its domain, a wide resource id",
            method: "POST",
            path: format!("/tags/{}", label(&wide_snapshot)),
            body: Some(json!({"tags": {"Wide": "w".repeat(MAX_TAG_VALUE_LEN)}})),
            sent: vec![wide_snapshot.clone(), "Wide".to_string()],
        },
        Refused {
            case: "TagResource, an identifier that is not an ARN at all",
            method: "POST",
            path: format!("/tags/{}", label(&not_an_arn)),
            body: Some(json!({"tags": {"Project": "lionfish"}})),
            sent: vec![not_an_arn.clone()],
        },
        Refused {
            case: "UntagResource, one key, a cluster ARN",
            method: "DELETE",
            path: format!("/tags/{}?tagKeys=Project", label(&absent_cluster)),
            body: None,
            sent: vec![absent_cluster.clone(), "Project".to_string()],
        },
        Refused {
            case: "UntagResource, several keys, a snapshot ARN in another account and region",
            method: "DELETE",
            path: format!(
                "/tags/{}?tagKeys=Owner&tagKeys=Stage&tagKeys=zz-cohort-9",
                label(&absent_snapshot)
            ),
            body: None,
            sent: vec![absent_snapshot.clone(), "zz-cohort-9".to_string()],
        },
        Refused {
            case: "UntagResource, a key at the top of its width, a wide resource id",
            method: "DELETE",
            path: format!("/tags/{}?tagKeys={widest_key}", label(&wide_snapshot)),
            body: None,
            sent: vec![wide_snapshot.clone(), widest_key.clone()],
        },
        Refused {
            case: "UntagResource, an identifier that is not an ARN at all",
            method: "DELETE",
            path: format!("/tags/{}?tagKeys=Project", label(&not_an_arn)),
            body: None,
            sent: vec![not_an_arn.clone()],
        },
    ];

    let mut served = BTreeSet::new();
    for refusal in refusals {
        let case = refusal.case;
        let (status, error_type, body) =
            answer(&router, refusal.method, &refusal.path, refusal.body).await;
        assert_eq!(
            status, 404,
            "case {case:?}: an unresolved ARN is HTTP 404, got {status} with {body}"
        );
        let class = shape_named_on_the_wire(case, &error_type);
        assert_eq!(
            class, TAGGING_NOT_FOUND_CLASS,
            "case {case:?}: expected the class {TAGGING_NOT_FOUND_CLASS:?}, got {error_type:?}"
        );
        // A client that reads the header and one that reads the body resolve ONE class.
        assert_eq!(
            class,
            error_code(&body),
            "case {case:?}: the header and the body must name one class, got {class:?} and \
             {body}"
        );
        // Nothing the request sent, and nothing of this service's own infrastructure, rides
        // in the header it is refused with.
        let named = error_type.clone().unwrap_or_default();
        for sent in refusal
            .sent
            .iter()
            .cloned()
            .chain([locator_this_wire_does_not_carry()])
        {
            assert!(
                !named.contains(sent.as_str()),
                "case {case:?}: the header is the class alone, got {named:?} carrying {sent:?}"
            );
        }
        served.insert(named);
    }

    // ONE value over the whole table: a header composed from the class served alone cannot
    // vary with the operation, the identifier or the payload.
    assert_eq!(
        served,
        [TAGGING_NOT_FOUND_CLASS.to_string()]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "case \"the whole tag-write surface\": expected only \
         {TAGGING_NOT_FOUND_CLASS:?}, got {served:?}"
    );
}

#[tokio::test]
async fn the_form_is_the_same_whichever_class_was_served() {
    // The scope of the rule: WHICH class is named moves with the failure; the form it is
    // named in does not. Three classes of this service, one of them raised on the very
    // operation the tagging frontend's class answers above.
    let router = emulator();
    let held = create_arn(&router, "tag-write-refusal-classes").await;
    let absent_cluster = format!(
        "arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:cluster/5c5c5c5c-1111-4222-9333-444455556666"
    );

    let rows: Vec<Classed> = vec![
        Classed {
            case: "TagResource on an ARN no resource carries",
            method: "POST",
            path: format!("/tags/{}", label(&absent_cluster)),
            body: Some(json!({"tags": {"Project": "lionfish"}})),
            status: 404,
            class: TAGGING_NOT_FOUND_CLASS,
        },
        Classed {
            case: "TagResource on a held ARN with one tag more than the domain allows",
            method: "POST",
            path: format!("/tags/{}", label(&held)),
            body: Some(tags_of(MAX_TAGS + 1)),
            status: 400,
            class: VALIDATION_CLASS,
        },
        Classed {
            case: "GetCluster of an absent cluster, a TYPED identifier",
            method: "GET",
            path: format!("/cluster/{}", label(&absent_cluster)),
            body: None,
            status: 404,
            class: MODELLED_NOT_FOUND_CLASS,
        },
    ];

    let mut named_classes = BTreeSet::new();
    for row in rows {
        let (case, status, class) = (row.case, row.status, row.class);
        let (actual, error_type, answered) = answer(&router, row.method, &row.path, row.body).await;
        assert_eq!(
            actual, status,
            "case {case:?}: expected HTTP {status}, got {actual} with {answered}"
        );
        let named = shape_named_on_the_wire(case, &error_type);
        assert_eq!(
            named, class,
            "case {case:?}: expected the class {class:?} alone, got {error_type:?}"
        );
        assert_eq!(
            named,
            error_code(&answered),
            "case {case:?}: the header and the body must name one class, got {named:?} and \
             {answered}"
        );
        named_classes.insert(named);
    }

    // Three different classes, each named by itself: the form is not keyed to one class, and
    // no class picked up a qualifier the others did not.
    assert_eq!(
        named_classes,
        [
            TAGGING_NOT_FOUND_CLASS.to_string(),
            VALIDATION_CLASS.to_string(),
            MODELLED_NOT_FOUND_CLASS.to_string(),
        ]
        .into_iter()
        .collect::<BTreeSet<_>>(),
        "case \"three classes of one service\": expected each class named by itself, got \
         {named_classes:?}"
    );
}
