// SPDX-License-Identifier: CC0-1.0

//! The ARN this service mints for a subscription, field by field.
//!
//! ONE rule is pinned: a subscription is an ACCOUNT-GLOBAL resource, so the ARN that names
//! one carries this service's namespace, an EMPTY Region field, the account the
//! subscription was bought for, and a `subscription`-typed resource — written
//! `<type>:<id>` — whose id carries the prefix every published subscription id has. The id
//! itself is per run and opaque: nothing below asserts its value, only that it is one of
//! the published form and that it is the caller's handle on the record.
//!
//! `Subscription$arn` targets `SubscriptionArn`, a `@length(1..2048)` string carrying
//! `@arnReference` to `AWS::PricingPlanManager::Subscription` and no `@pattern`
//! (`smithy_query(query="shape", shape="SubscriptionArn")`), so the model fixes the
//! LENGTH and that the value is an ARN of this service's resource; which fields that ARN
//! fills is the service's own published form, asserted here. The ARN is a contract rather
//! than a cosmetic string: a client stores it, parses it, hands it back to this service in
//! every operation that takes one, and writes resource patterns against it — so a Region
//! in the name of a global resource, or an id outside the published form, is a value no
//! caller can use.
//!
//! The rows differ along what the rule generalises over: the plan family, the tier, the
//! number and kind of resources covered, the approval mode, and — the dimension this rule
//! is about — the Region the call was SIGNED for, which must leave no trace in the minted
//! name. A second test carries each minted ARN back through the readers and through a
//! writer, so the published form is also the form the service itself accepts.
//!
//! The HTTP harness, the create body and the resource-ARN forms the owning services mint
//! are the sibling suites' own and are not copied here; what this file adds is the one
//! thing they cannot express — a `CreateSubscription` signed for a Region of the row's
//! choosing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::{
    ARN_NAMESPACE, SUBSCRIPTION_ID_PREFIX, SUBSCRIPTION_RESOURCE_TYPE,
};

use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, router, summary_for};

/// The canonical account id every emulated ARN carries, and so the account a minted
/// subscription ARN names.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The modelled maximum length of a `SubscriptionArn` (`@length(min: 1, max: 2048)`).
const MAX_ARN_LENGTH: usize = 2048;

/// One subscription to create, and the Region its `CreateSubscription` is signed for.
struct Row {
    label: &'static str,
    family: &'static str,
    /// A tier of the published ladder (`Subscription$planTier`: "such as `FREE`, `PRO`,
    /// `BUSINESS`, or `PREMIUM`").
    tier: &'static str,
    approval: Option<&'static str>,
    /// The resources the subscription covers, by kind; [`resources`] turns them into the
    /// ARNs the owning services mint.
    held: &'static [&'static str],
    /// The Region in the SigV4 credential scope of the create — which the minted ARN must
    /// not name, whichever one it is.
    signed_for: &'static str,
}

/// The rows: plan families, tiers, resource sets, approval modes and signing Regions.
const ROWS: &[Row] = &[
    Row {
        label: "the free CloudFront tier signed for us-east-1",
        family: "CloudFront",
        tier: "FREE",
        approval: Some("IMMEDIATE"),
        held: &["distribution", "web-acl"],
        signed_for: "us-east-1",
    },
    Row {
        label: "a paid CloudFront tier signed for eu-west-1",
        family: "CloudFront",
        tier: "PRO",
        approval: None,
        held: &["distribution", "web-acl", "zone"],
        signed_for: "eu-west-1",
    },
    Row {
        label: "a CloudFront tier held for approval, signed for ap-southeast-2",
        family: "CloudFront",
        tier: "BUSINESS",
        approval: Some("MANUAL"),
        held: &["distribution", "web-acl"],
        signed_for: "ap-southeast-2",
    },
    Row {
        label: "the top CloudFront tier over four resources, signed for sa-east-1",
        family: "CloudFront",
        tier: "PREMIUM",
        approval: Some("IMMEDIATE"),
        held: &["distribution", "web-acl", "zone", "kvs"],
        signed_for: "sa-east-1",
    },
    Row {
        label: "another plan family over one resource, signed for us-west-2",
        family: "Route53",
        tier: "FREE",
        approval: None,
        held: &["zone"],
        signed_for: "us-west-2",
    },
    Row {
        label: "another plan family at a paid tier, signed for ca-central-1",
        family: "Route53",
        tier: "BUSINESS",
        approval: Some("IMMEDIATE"),
        held: &["zone", "kvs"],
        signed_for: "ca-central-1",
    },
];

/// The ARNs row `index` covers, each one its own: a resource is covered by at most one
/// subscription, so no two rows may name the same resource.
fn resources(index: usize, kinds: &[&str]) -> Vec<String> {
    kinds
        .iter()
        .map(|kind| match *kind {
            "distribution" => distribution(&format!("EARNFORM{index}")),
            "web-acl" => web_acl(&format!("acl-arn-form-{index}")),
            "zone" => hosted_zone(&format!("ZARNFORM{index}")),
            "kvs" => key_value_store(&format!("kvs-arn-form-{index}")),
            other => panic!("the rows name no resource kind {other:?}"),
        })
        .collect()
}

/// `CreateSubscription` for row `index`, signed for the Region that row names.
///
/// The crate's shared harness signs one fixed Region, which is exactly the dimension this
/// suite varies, so the request is built here; everything else about it — the path, the
/// body, the response reading — is the harness's.
async fn create_signed_for_its_region(
    router: &MultiServiceRouter,
    index: usize,
    row: &Row,
) -> Value {
    let region = row.signed_for;
    let body = create_body_naming(
        row.family,
        row.tier,
        &resources(index, row.held),
        row.approval,
    );
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://pricingplanmanager.{region}.amazonaws.com/v1/CreateSubscription"
        ))
        .header("host", format!("pricingplanmanager.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/pricingplanmanager/\
                 aws4_request, SignedHeaders=host;x-amz-date, Signature=0000000000000000000000\
                 0000000000000000000000000000000000000000"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {}: CreateSubscription signed for {region} must succeed, got {status} {body:?}",
        row.label
    );
    body
}

/// The subscription id in `arn`, after every field of the published form has been checked:
/// this service's namespace, no Region, the canonical account and a colon-separated
/// `subscription` resource whose id carries the published prefix.
fn published_subscription_id(case: &str, arn: &str) -> String {
    let parsed = service_common::arn::parse(arn)
        .unwrap_or_else(|| panic!("case {case}: {arn:?} must be a well-formed ARN"));
    assert_eq!(
        parsed.partition, "aws",
        "case {case}: expected the aws partition, got {arn:?}"
    );
    assert_eq!(
        parsed.vendor, ARN_NAMESPACE,
        "case {case}: expected this service's namespace, got {arn:?}"
    );
    assert_eq!(
        parsed.region, "",
        "case {case}: a subscription is account-global, so its ARN names no Region, got {arn:?}"
    );
    assert_eq!(
        parsed.account, ACCOUNT,
        "case {case}: expected the account the subscription was bought for, got {arn:?}"
    );
    let id = service_common::arn::resource_id_of_type(arn, SUBSCRIPTION_RESOURCE_TYPE)
        .unwrap_or_else(|| panic!("case {case}: {arn:?} must name a subscription resource"));
    assert_eq!(
        parsed.resource,
        format!("{SUBSCRIPTION_RESOURCE_TYPE}:{id}"),
        "case {case}: the resource type is colon-separated, got {arn:?}"
    );
    let rest = id.strip_prefix(SUBSCRIPTION_ID_PREFIX).unwrap_or_else(|| {
        panic!(
            "case {case}: a published subscription id carries the {SUBSCRIPTION_ID_PREFIX:?} \
             prefix, got {id:?} in {arn:?}"
        )
    });
    assert!(
        !rest.is_empty()
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "case {case}: the id past the prefix must be a non-empty ARN-safe value, got {id:?}"
    );
    assert!(
        (1..=MAX_ARN_LENGTH).contains(&arn.len()),
        "case {case}: the modelled length of a SubscriptionArn is 1..={MAX_ARN_LENGTH}, got {} \
         in {arn:?}",
        arn.len()
    );
    id.to_string()
}

/// The rule: whatever the plan, the resources or the Region the call was signed for, the
/// minted ARN is the published account-global form, and no two subscriptions share one.
#[tokio::test]
async fn a_minted_subscription_arn_is_account_global_and_names_a_published_id() {
    let router = router();
    let mut seen: Vec<(String, &str)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let created = create_signed_for_its_region(&router, index, row).await;
        let arn = created["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {}: arn is @required, got {created:?}", row.label))
            .to_string();
        published_subscription_id(row.label, &arn);
        if let Some((_, other)) = seen.iter().find(|(minted, _)| *minted == arn) {
            panic!(
                "case {}: {arn:?} was already minted for case {other:?}",
                row.label
            );
        }
        seen.push((arn, row.label));
    }
    assert_eq!(
        seen.len(),
        ROWS.len(),
        "every row must have minted one ARN, got {seen:?}"
    );
}

/// The published form is also the form this service READS: the ARN a create minted is
/// reported byte for byte by both reporting paths and accepted by a writer that takes one,
/// whichever Region the create was signed for and whichever Region the later call is.
#[tokio::test]
async fn the_minted_arn_is_what_every_reader_reports_and_what_a_writer_accepts() {
    let router = router();
    for (index, row) in ROWS.iter().enumerate() {
        let label = row.label;
        let created = create_signed_for_its_region(&router, index, row).await;
        let arn = created["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {label}: arn is @required, got {created:?}"))
            .to_string();

        let read = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
        assert_eq!(
            read.status, 200,
            "case {label}: the minted ARN must be readable, got {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.string("arn"),
            arn,
            "case {label}: GetSubscription must report the ARN the create minted"
        );

        let summary = summary_for(&router, &arn).await;
        assert_eq!(
            summary["arn"].as_str(),
            Some(arn.as_str()),
            "case {label}: the listing must report the ARN the create minted, got {summary:?}"
        );

        // A writer that takes a subscription ARN accepts it too, under the token the read
        // published: re-applying the tier the subscription already has is a write in place,
        // so the row's outcome is about the ARN and not about the tier ladder. A row still
        // held for approval is put into service first, because a tier change acts on a
        // subscription that is in service.
        let mut etag = read.require_etag(label);
        if read.string("status") == "PENDING_APPROVAL" {
            let approved = call(
                &router,
                "ApprovePaidSubscription",
                json!({"arn": arn.clone()}),
                Some(&etag),
            )
            .await;
            assert_eq!(
                approved.status, 200,
                "case {label}: a subscription held for approval must be approvable, got {} {:?}",
                approved.status, approved.body
            );
            etag = approved.require_etag(label);
        }
        let written = call(
            &router,
            "UpdateSubscription",
            json!({"arn": arn.clone(), "planTier": row.tier}),
            Some(&etag),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {label}: the minted ARN must be accepted by a writer, got {} {:?}",
            written.status, written.body
        );
        assert_eq!(
            written.body["arn"].as_str(),
            Some(arn.as_str()),
            "case {label}: the write must answer for the subscription the ARN names, got {:?}",
            written.body
        );
    }
}
