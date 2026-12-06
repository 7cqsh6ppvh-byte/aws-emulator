// SPDX-License-Identifier: CC0-1.0

//! Which of the TWO fixed sentences this service refuses an unresolvable
//! `ResourceArn` with, end to end over HTTP.
//!
//! Every operation that takes a caller-supplied `ResourceArn` reads it in two steps, and
//! the step the value fails is what the refusal says:
//!
//! * a value that does not parse as an ARN at all — a bare name, a URL, an ARN short of a
//!   field — identifies no SES resource, and so is refused `400 BadRequestException` with
//!   "Provided resource identifier is not an SES resource";
//! * a value that DOES parse as an ARN and is none of this service's resource ARNs —
//!   another vendor's resource, a vendor field spelled some other way, an SES ARN whose
//!   resource field names a type and no resource — is refused for its FORM, with
//!   "Provided ARN is not in SES resource ARN format".
//!
//! Both sentences are fixed text: neither carries the rejected value, the member it
//! arrived in, or anything else from the request.
//!
//! The table spans what the rule generalises over: the operation reading the ARN, the
//! vendor the ARN names, the partition, the Region and account fields (including the
//! empty ones AWS writes for a partition-global resource), the separator before the
//! resource id, and the form a non-ARN value takes. Each case drives the real wire path
//! through the shared harness in the sibling [`crate::configuration_sets`] suite, and the
//! final case shows the refusals changed nothing: a resource of an admitted kind still
//! associates and still lists.

use serde_json::{json, Value};

use crate::configuration_sets::{Reply, Ses};
use crate::contact_lists::query_escaped;

/// The one account this emulator serves.
const ACCOUNT_ID: &str = "000000000000";

/// The Region the harness signs its calls for.
const REGION: &str = "us-east-1";

/// The tenant the association surfaces name: the tenant is resolved after the ARN is
/// read, but one that exists keeps every case about the ARN.
const TENANT: &str = "holder";

/// The sentence a `ResourceArn` that is no ARN at all earns. Spelled out here rather than
/// read from the crate, so a change to the handler's wording fails these rows.
const NOT_AN_SES_RESOURCE: &str = "Provided resource identifier is not an SES resource";

/// The sentence a `ResourceArn` that IS an ARN yet is none of this service's resource ARNs
/// earns. Spelled out here rather than read from the crate.
const NOT_IN_SES_ARN_FORMAT: &str = "Provided ARN is not in SES resource ARN format";

/// One answered call, boxed so operations of different shapes sit in one table.
type Answered<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Reply> + 'a>>;

/// How a row makes its operation's call, carrying the `ResourceArn` given.
type Call = for<'a> fn(&'a Ses, String) -> Answered<'a>;

/// Every operation whose caller-supplied `ResourceArn` names the resource it acts on, as a
/// call this suite can make for any value of it.
fn surfaces() -> Vec<(&'static str, Call)> {
    vec![
        (
            "CreateTenantResourceAssociation",
            (|ses, arn| {
                Box::pin(async move {
                    ses.call(
                        "POST",
                        "/v2/email/tenants/resources",
                        Some(json!({"TenantName": TENANT, "ResourceArn": arn})),
                    )
                    .await
                })
            }) as Call,
        ),
        (
            "DeleteTenantResourceAssociation",
            (|ses, arn| {
                Box::pin(async move {
                    ses.call(
                        "POST",
                        "/v2/email/tenants/resources/delete",
                        Some(json!({"TenantName": TENANT, "ResourceArn": arn})),
                    )
                    .await
                })
            }) as Call,
        ),
        (
            "ListResourceTenants",
            (|ses, arn| {
                Box::pin(async move {
                    ses.call(
                        "POST",
                        "/v2/email/resources/tenants/list",
                        Some(json!({"ResourceArn": arn})),
                    )
                    .await
                })
            }) as Call,
        ),
        (
            "TagResource",
            (|ses, arn| {
                Box::pin(async move {
                    ses.call(
                        "POST",
                        "/v2/email/tags",
                        Some(json!({
                            "ResourceArn": arn,
                            "Tags": [{"Key": "team", "Value": "growth"}],
                        })),
                    )
                    .await
                })
            }) as Call,
        ),
        (
            "UntagResource",
            (|ses, arn| {
                Box::pin(async move {
                    // Both members are `@httpQuery`, so the value arrives escaped the way
                    // an SDK escapes a query component.
                    ses.call(
                        "DELETE",
                        &format!(
                            "/v2/email/tags?ResourceArn={}&TagKeys=team",
                            query_escaped(&arn)
                        ),
                        None,
                    )
                    .await
                })
            }) as Call,
        ),
        (
            "ListTagsForResource",
            (|ses, arn| {
                Box::pin(async move {
                    ses.call(
                        "GET",
                        &format!("/v2/email/tags?ResourceArn={}", query_escaped(&arn)),
                        None,
                    )
                    .await
                })
            }) as Call,
        ),
    ]
}

/// Values that parse as an ARN and are none of this service's resource ARNs, so the
/// refusal is about the FORM they are written in.
fn arns_that_are_no_ses_resource_arn() -> Vec<(&'static str, String)> {
    vec![
        (
            "a notification topic",
            format!("arn:aws:sns:{REGION}:{ACCOUNT_ID}:alerts-topic"),
        ),
        (
            "a queue of another vendor",
            format!("arn:aws:sqs:{REGION}:{ACCOUNT_ID}:queue/news"),
        ),
        (
            "a partition-global resource of another vendor",
            "arn:aws:s3:::reports-bucket/key".to_string(),
        ),
        (
            "another vendor's resource in another partition",
            format!("arn:aws-cn:lambda:cn-north-1:{ACCOUNT_ID}:function:sender"),
        ),
        (
            "an email-adjacent vendor whose namespace only starts like this one",
            format!("arn:aws:sesv2:{REGION}:{ACCOUNT_ID}:configuration-set/nightly"),
        ),
        (
            "this service's namespace spelled in upper case",
            format!("arn:aws:SES:{REGION}:{ACCOUNT_ID}:configuration-set/nightly"),
        ),
        (
            "an SES ARN naming a resource type and no resource",
            format!("arn:aws:ses:{REGION}:{ACCOUNT_ID}:configuration-set"),
        ),
        (
            "an SES ARN whose resource id after a slash is empty",
            format!("arn:aws:ses:{REGION}:{ACCOUNT_ID}:identity/"),
        ),
        (
            "an SES ARN whose resource id after a colon is empty",
            format!("arn:aws:ses:{REGION}:{ACCOUNT_ID}:template:"),
        ),
        (
            "an SES ARN with no Region or account at all",
            "arn:aws:ses:::configuration-set".to_string(),
        ),
    ]
}

/// Values that do not parse as an ARN, so they identify no SES resource.
fn values_that_are_no_arn() -> Vec<(&'static str, String)> {
    vec![
        ("a bare resource name", "nightly".to_string()),
        ("text with spaces in it", "not an arn at all".to_string()),
        (
            "a URL rather than an ARN",
            "https://example.com/configuration-set/nightly".to_string(),
        ),
        (
            "an ARN short of a field",
            format!("arn:aws:ses:{REGION}:configuration-set/nightly"),
        ),
        (
            "a value whose first field is not the ARN prefix",
            format!("urn:aws:ses:{REGION}:{ACCOUNT_ID}:configuration-set/nightly"),
        ),
        (
            "an ARN with no vendor field",
            format!("arn:aws::{REGION}:{ACCOUNT_ID}:configuration-set/nightly"),
        ),
    ]
}

/// Create the tenant the association surfaces name.
async fn seed_tenant(ses: &Ses) {
    let created = ses
        .call(
            "POST",
            "/v2/email/tenants",
            Some(json!({"TenantName": TENANT})),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "seeding the tenant: expected HTTP 200 from CreateTenant, got {} {:?}",
        created.status,
        created.message()
    );
}

/// Assert one call was refused `400 BadRequestException` with exactly `expected`, and that
/// the sentence carries no part of the request.
fn refused_with(case: &str, refused: &Reply, value: &str, expected: &str) {
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (400, "BadRequestException"),
        "case {case:?}: expected 400 BadRequestException, got {} {:?}",
        refused.status,
        refused.message()
    );
    assert_eq!(
        refused.message(),
        expected,
        "case {case:?}: expected the refusal to read {expected:?}, got {:?}",
        refused.message()
    );
    assert!(
        !refused.message().contains(value),
        "case {case:?}: the refusal must not echo the rejected value, got {:?}",
        refused.message()
    );
}

#[tokio::test]
async fn an_arn_that_is_no_ses_resource_arn_is_refused_for_its_form() {
    let ses = Ses::new();
    seed_tenant(&ses).await;

    for (surface, call) in surfaces() {
        for (form, value) in arns_that_are_no_ses_resource_arn() {
            let case = format!("{surface} with {form}");
            let refused = call(&ses, value.clone()).await;
            refused_with(&case, &refused, &value, NOT_IN_SES_ARN_FORMAT);
        }
    }
}

#[tokio::test]
async fn a_value_that_is_no_arn_is_refused_for_identifying_no_ses_resource() {
    let ses = Ses::new();
    seed_tenant(&ses).await;

    for (surface, call) in surfaces() {
        for (form, value) in values_that_are_no_arn() {
            let case = format!("{surface} with {form}");
            let refused = call(&ses, value.clone()).await;
            refused_with(&case, &refused, &value, NOT_AN_SES_RESOURCE);
        }
    }
}

#[tokio::test]
async fn neither_refusal_touches_what_the_account_holds() {
    let ses = Ses::new();
    seed_tenant(&ses).await;
    let held = format!("arn:aws:ses:{REGION}:{ACCOUNT_ID}:configuration-set/nightly");
    let created = ses
        .call(
            "POST",
            "/v2/email/configuration-sets",
            Some(json!({"ConfigurationSetName": "nightly"})),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "seeding the set: expected HTTP 200 from CreateConfigurationSet, got {} {:?}",
        created.status,
        created.message()
    );

    // Every refused form, over every surface, before anything is associated.
    for (surface, call) in surfaces() {
        for (form, value) in arns_that_are_no_ses_resource_arn()
            .into_iter()
            .chain(values_that_are_no_arn())
        {
            let case = format!("{surface} with {form}");
            let refused = call(&ses, value.clone()).await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400, got {} {:?}",
                refused.status,
                refused.message()
            );
        }
    }

    // The set of an admitted kind still associates, and both views report it.
    let associated = ses
        .call(
            "POST",
            "/v2/email/tenants/resources",
            Some(json!({"TenantName": TENANT, "ResourceArn": held})),
        )
        .await;
    assert_eq!(
        associated.status, 200,
        "expected HTTP 200 associating the held set, got {} {:?}",
        associated.status,
        associated.message()
    );
    let listed = ses
        .call(
            "POST",
            "/v2/email/tenants/resources/list",
            Some(json!({"TenantName": TENANT})),
        )
        .await;
    let rows = listed.member("TenantResources");
    let resources: Vec<String> = rows
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.get("ResourceArn")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        resources,
        vec![held.clone()],
        "the tenant must report exactly the resource it holds, got {rows:?}"
    );
}
