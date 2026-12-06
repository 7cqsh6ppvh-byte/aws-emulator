// SPDX-License-Identifier: CC0-1.0

//! How every operation that takes a caller-supplied `ResourceArn` naming the resource it
//! acts on answers a value it cannot resolve, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with this
//! service registered — through the shared harness in the sibling
//! [`crate::configuration_sets`] suite, so routing, deserialization, the handler and the
//! error envelope are all exercised.
//!
//! The rules these cases pin:
//!
//! * a `ResourceArn` that identifies no SES resource the operation addresses is refused
//!   `400 BadRequestException` with one of TWO fixed sentences, whichever operation read
//!   it: a value that is no ARN at all (and an SES resource ARN of a kind the operation
//!   does not address) identifies no SES resource, while a value that IS an ARN yet is
//!   none of this service's resource ARNs is refused for its form; neither sentence
//!   carries any part of the request;
//! * a `ResourceArn` that IS one the operation addresses but names a resource the account
//!   does not hold in the Region the call is signed for is the other refusal a caller has
//!   to tell apart: `404 NotFoundException` naming the missing resource, and the account's
//!   own Region and account are what "holds" means, so the same resource's ARN written for
//!   another Region, account or partition is reported missing too;
//! * once the resource exists, the very same calls are served — so neither refusal is a
//!   surface that simply does not work.
//!
//! The tables span what the rules generalise over: the operation that reads the ARN (the
//! tenant-resource association surface's create, delete and resource-keyed listing, and
//! the tagging surface's write, removal and read), the FORM the unresolvable value takes,
//! the resource KIND a well-formed ARN names, and the Region, account and partition it
//! carries. The kinds the tagging surface addresses but a tenant cannot hold are pinned
//! beside that surface's own cases in [`crate::resource_tags`].

use serde_json::{json, Value};

use crate::configuration_sets::{Reply, Ses};
use crate::contact_lists::query_escaped;
use service_com_amazonaws_sesv2_simpleemailservice_v2::state;

/// The one account this emulator serves, and so the account every ARN it resolves carries.
const ACCOUNT_ID: &str = "000000000000";

/// The Region the shared harness signs its calls for.
const HOME: &str = "us-east-1";

/// The tenant every case names: the association surface resolves the tenant before the
/// resource, so one that exists is what lets a case be about the resource.
const TENANT: &str = "holder";

/// AWS's fixed sentence for a `ResourceArn` that is no ARN at all, so it identifies no SES
/// resource. Spelled out here rather than read from the crate, so a change to the
/// handler's wording fails these rows.
const NOT_AN_SES_RESOURCE: &str = "Provided resource identifier is not an SES resource";

/// AWS's fixed sentence for a `ResourceArn` that IS an ARN yet is none of this service's
/// resource ARNs. Spelled out here rather than read from the crate.
const NOT_IN_SES_ARN_FORMAT: &str = "Provided ARN is not in SES resource ARN format";

/// The sentence the tenant-resource surface reports a resource of a kind a tenant may hold
/// that the account does not hold with: the kind's label and the id the ARN addresses it
/// by, in angle brackets, ending in a colon. Spelled out here rather than read from the
/// crate.
fn missing_resource(label: &str, resource_id: &str) -> String {
    format!("{label} <{resource_id}> does not exist:")
}

/// One operation that reads a caller-supplied `ResourceArn`, as a call this suite can make
/// for any value of it.
struct Surface {
    /// The operation's name, named in every assertion.
    case: &'static str,
    /// Whether a tenant-resource operation (which narrows the kinds it addresses to the
    /// three a tenant may hold) or a tagging one.
    tenant_surface: bool,
    /// The call, signed for the Region named, carrying the `ResourceArn` given.
    call: Call,
}

/// One answered call, boxed so operations of different shapes sit in one table.
type Answered<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Reply> + 'a>>;

/// How a row makes its operation's call: the harness, the Region to sign for, and the
/// `ResourceArn` to carry.
type Call = for<'a> fn(&'a Ses, &'static str, String) -> Answered<'a>;

/// Every operation whose `ResourceArn` names the resource the call acts on.
fn surfaces() -> Vec<Surface> {
    vec![
        Surface {
            case: "CreateTenantResourceAssociation",
            tenant_surface: true,
            call: |ses, region, arn| {
                Box::pin(async move {
                    ses.call_in(
                        region,
                        "POST",
                        "/v2/email/tenants/resources",
                        Some(json!({"TenantName": TENANT, "ResourceArn": arn})),
                    )
                    .await
                })
            },
        },
        Surface {
            case: "DeleteTenantResourceAssociation",
            tenant_surface: true,
            call: |ses, region, arn| {
                Box::pin(async move {
                    ses.call_in(
                        region,
                        "POST",
                        "/v2/email/tenants/resources/delete",
                        Some(json!({"TenantName": TENANT, "ResourceArn": arn})),
                    )
                    .await
                })
            },
        },
        Surface {
            case: "ListResourceTenants",
            tenant_surface: true,
            call: |ses, region, arn| {
                Box::pin(async move {
                    ses.call_in(
                        region,
                        "POST",
                        "/v2/email/resources/tenants/list",
                        Some(json!({"ResourceArn": arn})),
                    )
                    .await
                })
            },
        },
        Surface {
            case: "TagResource",
            tenant_surface: false,
            call: |ses, region, arn| {
                Box::pin(async move {
                    ses.call_in(
                        region,
                        "POST",
                        "/v2/email/tags",
                        Some(json!({
                            "ResourceArn": arn,
                            "Tags": [{"Key": "team", "Value": "growth"}],
                        })),
                    )
                    .await
                })
            },
        },
        Surface {
            case: "UntagResource",
            tenant_surface: false,
            call: |ses, region, arn| {
                Box::pin(async move {
                    // `ResourceArn` and `TagKeys` are `@httpQuery` members, so both reach
                    // the service escaped the way an SDK escapes a query component.
                    ses.call_in(
                        region,
                        "DELETE",
                        &format!(
                            "/v2/email/tags?ResourceArn={}&TagKeys=team",
                            query_escaped(&arn)
                        ),
                        None,
                    )
                    .await
                })
            },
        },
        Surface {
            case: "ListTagsForResource",
            tenant_surface: false,
            call: |ses, region, arn| {
                Box::pin(async move {
                    ses.call_in(
                        region,
                        "GET",
                        &format!("/v2/email/tags?ResourceArn={}", query_escaped(&arn)),
                        None,
                    )
                    .await
                })
            },
        },
    ]
}

/// The forms a `ResourceArn` identifying no SES resource arrives in, each with the
/// sentence its form earns.
///
/// Every row is a value the service's own ARN read resolves to no resource at all
/// (`state::ses_resource_of`). The two sentences split the rows by FORM: a value that is
/// no ARN — a bare name, text with spaces, a URL, an ARN missing a field — identifies no
/// SES resource, while one that parses as an ARN and is none of this service's resource
/// ARNs — another vendor's, a vendor field spelled otherwise, an SES ARN naming a type and
/// no resource — is refused for its form.
fn no_ses_resource_values() -> Vec<(&'static str, String, &'static str)> {
    vec![
        ("a bare resource name", "nightly".to_string(), NOT_AN_SES_RESOURCE),
        (
            "a value with spaces in it",
            "not an arn at all".to_string(),
            NOT_AN_SES_RESOURCE,
        ),
        (
            "a URL rather than an ARN",
            "https://example.com/configuration-set/nightly".to_string(),
            NOT_AN_SES_RESOURCE,
        ),
        (
            "an ARN missing a field",
            format!("arn:aws:ses:{HOME}:configuration-set/nightly"),
            NOT_AN_SES_RESOURCE,
        ),
        (
            "another vendor's resource",
            format!("arn:aws:sns:{HOME}:{ACCOUNT_ID}:alerts-topic"),
            NOT_IN_SES_ARN_FORMAT,
        ),
        (
            "the vendor field in another case",
            format!("arn:aws:SES:{HOME}:{ACCOUNT_ID}:configuration-set/nightly"),
            NOT_IN_SES_ARN_FORMAT,
        ),
        (
            "a resource type naming no resource",
            format!("arn:aws:ses:{HOME}:{ACCOUNT_ID}:configuration-set"),
            NOT_IN_SES_ARN_FORMAT,
        ),
        (
            "a resource type whose id is empty",
            format!("arn:aws:ses:{HOME}:{ACCOUNT_ID}:identity/"),
            NOT_IN_SES_ARN_FORMAT,
        ),
    ]
}

/// The kinds an SES ARN can name that the tenant-resource surface does not address: the
/// resource is SES's, but a tenant can hold only an email identity, a configuration set or
/// an email template (`state::TENANT_RESOURCE_TYPES`), so that surface identifies no
/// resource it can act on in these either.
fn kinds_a_tenant_cannot_hold() -> Vec<(&'static str, String)> {
    vec![
        (
            "a contact list",
            format!("arn:aws:ses:{HOME}:{ACCOUNT_ID}:contact-list/news"),
        ),
        (
            "a dedicated IP pool",
            format!("arn:aws:ses:{HOME}:{ACCOUNT_ID}:dedicated-ip-pool/pool-1"),
        ),
        (
            "a tenant",
            format!("arn:aws:ses:{HOME}:{ACCOUNT_ID}:tenant/other/tn-1"),
        ),
    ]
}

/// Create the tenant every case names.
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
        created.status, created.message()
    );
}

#[tokio::test]
async fn every_surface_words_a_resource_arn_that_is_no_ses_resource_by_the_form_it_took() {
    let ses = Ses::new();
    seed_tenant(&ses).await;

    for surface in surfaces() {
        for (form, value, expected) in no_ses_resource_values() {
            let case = format!("{} with {form}", surface.case);
            let refused = (surface.call)(&ses, HOME, value.clone()).await;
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
                !refused.message().contains(&value),
                "case {case:?}: the refusal must not echo the rejected value, got {:?}",
                refused.message()
            );
        }
    }
}

#[tokio::test]
async fn the_tenant_resource_surface_refuses_a_kind_a_tenant_cannot_hold_the_same_way() {
    let ses = Ses::new();
    seed_tenant(&ses).await;

    for surface in surfaces().into_iter().filter(|one| one.tenant_surface) {
        for (kind, value) in kinds_a_tenant_cannot_hold() {
            let case = format!("{} with {kind}", surface.case);
            let refused = (surface.call)(&ses, HOME, value.clone()).await;
            assert_eq!(
                (refused.status, refused.error_code().as_str()),
                (400, "BadRequestException"),
                "case {case:?}: expected 400 BadRequestException, got {} {:?}",
                refused.status,
                refused.message()
            );
            assert_eq!(
                refused.message(),
                NOT_AN_SES_RESOURCE,
                "case {case:?}: expected the refusal to read {NOT_AN_SES_RESOURCE:?}, got {:?}",
                refused.message()
            );
        }
    }
}

/// One kind a tenant may hold: the ARN of a resource of that kind, how a refusal names
/// that kind, the id its ARN addresses it by, and the call that creates it.
struct Kind {
    case: &'static str,
    resource_arn: String,
    label: &'static str,
    resource_id: &'static str,
    create: (&'static str, Value),
}

/// Each kind a tenant may hold, with the create call of its own: the three `ResourceType`
/// values the model binds (`smithy_query(query="shape",shape="ResourceType")`:
/// `EMAIL_IDENTITY`, `CONFIGURATION_SET`, `EMAIL_TEMPLATE`), each written as the ARN SES
/// addresses that kind with.
fn kinds_a_tenant_can_hold() -> Vec<Kind> {
    vec![
        Kind {
            case: "a configuration set",
            resource_arn: state::configuration_set_arn(HOME, "nightly"),
            label: "Configuration set",
            resource_id: "nightly",
            create: (
                "/v2/email/configuration-sets",
                json!({"ConfigurationSetName": "nightly"}),
            ),
        },
        Kind {
            case: "an email identity",
            resource_arn: state::identity_arn(HOME, "sender@example.com"),
            label: "Email identity",
            resource_id: "sender@example.com",
            create: (
                "/v2/email/identities",
                json!({"EmailIdentity": "sender@example.com"}),
            ),
        },
        Kind {
            case: "an email template",
            resource_arn: state::email_template_arn(HOME, "welcome"),
            label: "Email template",
            resource_id: "welcome",
            create: (
                "/v2/email/templates",
                json!({
                    "TemplateName": "welcome",
                    "TemplateContent": {"Subject": "Hello", "Text": "Hi"},
                }),
            ),
        },
    ]
}

#[tokio::test]
async fn a_resource_the_account_does_not_hold_is_reported_missing_and_served_once_created() {
    for kind in kinds_a_tenant_can_hold() {
        let ses = Ses::new();
        seed_tenant(&ses).await;
        let expected = missing_resource(kind.label, kind.resource_id);

        // Nothing created the resource, so every operation of the association surface
        // reports it missing — and names it, rather than answering the sentence for a
        // value that is no SES resource at all.
        for surface in surfaces().into_iter().filter(|one| one.tenant_surface) {
            let case = format!("{} with {} before it exists", surface.case, kind.case);
            let refused = (surface.call)(&ses, HOME, kind.resource_arn.clone()).await;
            assert_eq!(
                (refused.status, refused.error_code().as_str()),
                (404, "NotFoundException"),
                "case {case:?}: expected 404 NotFoundException, got {} {:?}",
                refused.status,
                refused.message()
            );
            assert_eq!(
                refused.message(),
                expected,
                "case {case:?}: expected the refusal to read {expected:?}, got {:?}",
                refused.message()
            );
        }

        // Once the resource exists the same calls are served, and the association round
        // trips through both views of the one record.
        let (path, body) = kind.create.clone();
        let created = ses.call("POST", path, Some(body)).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: expected HTTP 200 creating the resource, got {} {:?}",
            kind.case, created.status, created.message()
        );
        for surface in surfaces().into_iter().filter(|one| one.tenant_surface) {
            let case = format!("{} with {} once it exists", surface.case, kind.case);
            let served = (surface.call)(&ses, HOME, kind.resource_arn.clone()).await;
            assert_eq!(
                served.status, 200,
                "case {case:?}: expected HTTP 200, got {} {:?}",
                served.status,
                served.message()
            );
        }
        // The delete above removed the association the create made, so make it again and
        // read it back through the resource's own listing.
        let associated = ses
            .call(
                "POST",
                "/v2/email/tenants/resources",
                Some(json!({"TenantName": TENANT, "ResourceArn": kind.resource_arn})),
            )
            .await;
        assert_eq!(
            associated.status, 200,
            "case {:?}: expected HTTP 200 associating the resource, got {} {:?}",
            kind.case, associated.status, associated.message()
        );
        let listed = ses
            .call(
                "POST",
                "/v2/email/resources/tenants/list",
                Some(json!({"ResourceArn": kind.resource_arn})),
            )
            .await;
        let rows = listed.member("ResourceTenants");
        let holders: Vec<String> = rows
            .as_array()
            .map(|rows| {
                rows.iter()
                    .map(|row| {
                        row.get("TenantName")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            holders,
            vec![TENANT.to_string()],
            "case {:?}: the resource must report the tenant holding it, got {rows:?}",
            kind.case
        );
    }
}

#[tokio::test]
async fn a_resource_of_another_region_account_or_partition_is_reported_missing() {
    let ses = Ses::new();
    seed_tenant(&ses).await;
    // One configuration set, created in the Region the calls below are signed for.
    let held = state::configuration_set_arn(HOME, "nightly");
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
    let associated = ses
        .call(
            "POST",
            "/v2/email/tenants/resources",
            Some(json!({"TenantName": TENANT, "ResourceArn": held})),
        )
        .await;
    assert_eq!(
        associated.status, 200,
        "seeding the association: expected HTTP 200, got {} {:?}",
        associated.status,
        associated.message()
    );

    // The same resource field, written for somewhere this call does not reach: another
    // Region, another account, another partition — and the Region the ARN carries read
    // against a call signed for that other Region, where the account holds no such set.
    for (case, region, resource_arn) in [
        (
            "another Region",
            HOME,
            format!("arn:aws:ses:eu-west-1:{ACCOUNT_ID}:configuration-set/nightly"),
        ),
        (
            "another account",
            HOME,
            format!("arn:aws:ses:{HOME}:111122223333:configuration-set/nightly"),
        ),
        (
            "another partition",
            HOME,
            "arn:aws-us-gov:ses:us-gov-west-1:111122223333:configuration-set/nightly".to_string(),
        ),
        (
            "this Region's ARN read by a call signed for another Region",
            "eu-west-1",
            state::configuration_set_arn(HOME, "nightly"),
        ),
    ] {
        for surface in surfaces().into_iter().filter(|one| one.tenant_surface) {
            let case = format!("{} with {case}", surface.case);
            let refused = (surface.call)(&ses, region, resource_arn.clone()).await;
            assert_eq!(
                (refused.status, refused.error_code().as_str()),
                (404, "NotFoundException"),
                "case {case:?}: expected 404 NotFoundException, got {} {:?}",
                refused.status,
                refused.message()
            );
            assert_eq!(
                refused.message(),
                missing_resource("Configuration set", "nightly"),
                "case {case:?}: the refusal must name the resource it did not find, got {:?}",
                refused.message()
            );
        }
    }

    // None of those refusals touched the association the account does hold.
    let listed = ses
        .call(
            "POST",
            "/v2/email/resources/tenants/list",
            Some(json!({"ResourceArn": held})),
        )
        .await;
    let rows = listed.member("ResourceTenants");
    assert_eq!(
        rows.as_array().map(Vec::len).unwrap_or_default(),
        1,
        "case {:?}: the held association must survive every refusal, got {rows:?}",
        "the held resource"
    );
}
