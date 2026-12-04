// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the metadata form types the SERVICE defines.
//!
//! Every case drives the service the way a client does — a real `restJson1` request
//! through the router — and uses only the response as evidence, so a handler answering
//! from a hardcoded value instead of from the store fails these tests.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A domain holds the form types Amazon DataZone defines (the `amazon.datazone.`
//!    namespace `FormTypeName`'s own pattern admits as a prefix) from the moment it is
//!    created, so `GetFormType` resolves one in any domain with no `CreateFormType` ever
//!    called for it, reporting its model, its revision and its status.
//! 2. Those form types are SERVICE-owned: they are attributed to no project and no user,
//!    and a caller can neither create nor delete one. A name that merely sits in the
//!    namespace without being one of them is an ordinary caller-owned form type.
//! 3. The annotations in a managed type's model are what a client reads it for: the
//!    members of the data quality form type that are summarised carry
//!    `@amazon.datazone#timeSeriesSummary`, and a searchable member carries
//!    `@amazon.datazone#searchable`.

use crate::harness::Emulator;
use serde_json::{json, Value};

/// The `FormTypeStatus` a usable form type carries (smithy_query shape="FormTypeStatus":
/// ENABLED | DISABLED).
const ENABLED: &str = "ENABLED";

/// The trait a time series form type's SUMMARISED members carry, and the one a member
/// indexed for search carries — both named in this service's own `CreateFormType` and
/// `GetFormType` documentation.
const SUMMARY_TRAIT: &str = "@amazon.datazone#timeSeriesSummary";
const SEARCHABLE_TRAIT: &str = "@amazon.datazone#searchable";

/// The instant the data point case imports its point at: a plain epoch second, which is
/// what a restJson1 timestamp carries on the wire.
const SERIES_INSTANT: i64 = 1_767_225_600;

/// One form type the service defines, as a client that never created it expects to read
/// it. The rows span the catalog the emulator registers: the data quality form type (the
/// one with summarised members), the types that describe a table in one of the sources
/// DataZone publishes from, and the types that carry an asset's common details or an
/// object collection — so the rule is asserted over the whole class, not over one name.
struct ManagedCase {
    /// The qualified `FormTypeIdentifier` the read addresses it by.
    name: &'static str,
    /// The structure the model is expected to declare: a managed type's model is the type
    /// itself, named without the namespace.
    structure: &'static str,
    /// The members annotated `@amazon.datazone#timeSeriesSummary`, in model order.
    summary_members: &'static [&'static str],
    /// The members annotated `@amazon.datazone#searchable`, in model order.
    searchable_members: &'static [&'static str],
}

fn managed_cases() -> Vec<ManagedCase> {
    vec![
        ManagedCase {
            name: "amazon.datazone.AssetCommonDetailsFormType",
            structure: "AssetCommonDetailsFormType",
            summary_members: &[],
            searchable_members: &["readMe"],
        },
        ManagedCase {
            // The one the data quality flow reads: its summarised members are what a
            // client has to discover before it posts or lists data quality points.
            name: "amazon.datazone.DataQualityResultFormType",
            structure: "DataQualityResultFormType",
            summary_members: &["passingPercentage", "evaluationsCount"],
            searchable_members: &[],
        },
        ManagedCase {
            name: "amazon.datazone.GlueTableFormType",
            structure: "GlueTableFormType",
            summary_members: &[],
            searchable_members: &["tableName", "tableDescription"],
        },
        ManagedCase {
            name: "amazon.datazone.RedshiftTableFormType",
            structure: "RedshiftTableFormType",
            summary_members: &[],
            searchable_members: &["tableName", "tableDescription"],
        },
        ManagedCase {
            name: "amazon.datazone.RelationalTableFormType",
            structure: "RelationalTableFormType",
            summary_members: &[],
            searchable_members: &["tableName", "tableDescription"],
        },
        ManagedCase {
            name: "amazon.datazone.S3ObjectCollectionFormType",
            structure: "S3ObjectCollectionFormType",
            summary_members: &[],
            searchable_members: &[],
        },
    ]
}

/// The `model.smithy` text of a form type read, or `"<absent>"` so an assertion says
/// which read carried no model.
fn model_smithy(answer: &crate::harness::Answer) -> String {
    answer
        .body
        .get("model")
        .and_then(|model| model.get("smithy"))
        .and_then(Value::as_str)
        .unwrap_or("<absent>")
        .to_string()
}

/// The members of a Smithy structure annotated with `annotation`, in the order they
/// appear — read the way a client reads them: a trait line, then the first member
/// declaration that follows it.
fn annotated_members(smithy: &str, annotation: &str) -> Vec<String> {
    let lines: Vec<&str> = smithy.lines().map(str::trim).collect();
    let mut members = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if *line != annotation {
            continue;
        }
        if let Some(member) = lines[index + 1..]
            .iter()
            .find(|next| !next.is_empty() && !next.starts_with('@') && !next.starts_with('}'))
            .and_then(|next| next.split(':').next())
        {
            members.push(member.trim().to_string());
        }
    }
    members
}

#[tokio::test]
async fn a_new_domain_serves_the_form_types_the_service_defines() {
    let dz = Emulator::new();
    let domain = dz.available_domain("managed-form-type-domain").await;
    // The domain's own creation instant: a managed form type is registered as part of
    // creating the domain, so it reports the same instant, and nothing was created by a
    // caller in between.
    let read_domain = dz.call("GET", &format!("/v2/domains/{domain}"), None).await;
    let domain_created_at = read_domain.body.get("createdAt").cloned();

    for case in managed_cases() {
        // No CreateFormType is called in this test at all: the read is the first call
        // that mentions the name.
        let got = dz
            .call(
                "GET",
                &format!("/v2/domains/{domain}/form-types/{}", case.name),
                None,
            )
            .await;
        assert_eq!(
            got.status, 200,
            "case {:?}: expected 200 from GetFormType with no create, got {} {:?}",
            case.name, got.status, got.body
        );
        for (member, expected) in [
            ("domainId", domain.clone()),
            ("name", case.name.to_string()),
            ("revision", "1".to_string()),
            ("status", ENABLED.to_string()),
        ] {
            assert_eq!(
                got.s(member),
                expected,
                "case {:?}: expected {member} to be {expected:?}, got {:?}",
                case.name,
                got.s(member)
            );
        }
        let smithy = model_smithy(&got);
        assert!(
            smithy.contains(&format!("structure {} {{", case.structure)),
            "case {:?}: expected the model to declare structure {}, got {smithy:?}",
            case.name,
            case.structure
        );
        assert_eq!(
            annotated_members(&smithy, SUMMARY_TRAIT),
            case.summary_members,
            "case {:?}: unexpected {SUMMARY_TRAIT} members in {smithy:?}",
            case.name
        );
        assert_eq!(
            annotated_members(&smithy, SEARCHABLE_TRAIT),
            case.searchable_members,
            "case {:?}: unexpected {SEARCHABLE_TRAIT} members in {smithy:?}",
            case.name
        );
        // Registered with the domain, not minted by this read.
        assert_eq!(
            got.body.get("createdAt").cloned(),
            domain_created_at,
            "case {:?}: expected the domain's own creation instant, got {:?}",
            case.name,
            got.body.get("createdAt")
        );
        // Service-owned: no project owns it, no user created it, and it originated in no
        // domain of this account.
        for member in ["owningProjectId", "originProjectId", "originDomainId", "createdBy"] {
            assert!(
                got.body.get(member).is_none(),
                "case {:?}: a service-defined form type is attributed to nobody, so \
                 {member} must be absent, got {:?}",
                case.name,
                got.body.get(member)
            );
        }

        // Addressing the revision it reports reads the same record; a revision it does
        // not have is a miss, exactly as for a caller's own form type.
        let pinned = dz
            .call(
                "GET",
                &format!("/v2/domains/{domain}/form-types/{}?revision=1", case.name),
                None,
            )
            .await;
        assert_eq!(
            (pinned.status, model_smithy(&pinned)),
            (200, smithy.clone()),
            "case {:?}: expected revision 1 to read the same record, got {} {:?}",
            case.name,
            pinned.status,
            pinned.body
        );
        let absent = dz
            .call(
                "GET",
                &format!("/v2/domains/{domain}/form-types/{}?revision=2", case.name),
                None,
            )
            .await;
        assert_eq!(
            (absent.status, absent.error_code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {:?}: a revision it does not have must miss, got {} {:?}",
            case.name,
            absent.status,
            absent.body
        );
    }
}

#[tokio::test]
async fn every_domain_holds_them_and_a_name_outside_the_catalog_still_misses() {
    let dz = Emulator::new();
    // Two domains created independently: a service-defined form type is in both, which is
    // what "every domain carries them" means.
    let first = dz.available_domain("managed-everywhere-one").await;
    let second = dz.available_domain("managed-everywhere-two").await;

    for domain in [&first, &second] {
        for case in managed_cases() {
            let got = dz
                .call(
                    "GET",
                    &format!("/v2/domains/{domain}/form-types/{}", case.name),
                    None,
                )
                .await;
            assert_eq!(
                (got.status, got.s("domainId"), got.s("name")),
                (200, domain.to_string(), case.name.to_string()),
                "case {:?} in domain {domain}: expected the domain's own copy, got {} {:?}",
                case.name,
                got.status,
                got.body
            );
        }
        // A name the service does NOT define is still a miss, whether or not it sits in
        // the service's namespace: seeding registers the catalog, not a whole prefix.
        for absent in [
            "amazon.datazone.NotAFormTypeTheServiceDefines",
            "amazon.datazone.DataQualityResultFormTypeExtended",
            "DataQualityResultFormType",
            "NeverCreatedForm",
        ] {
            let got = dz
                .call("GET", &format!("/v2/domains/{domain}/form-types/{absent}"), None)
                .await;
            assert_eq!(
                (got.status, got.error_code.as_str()),
                (404, "ResourceNotFoundException"),
                "case {absent:?} in domain {domain}: expected a miss, got {} {:?}",
                got.status,
                got.body
            );
        }
    }
}

#[tokio::test]
async fn a_form_type_the_service_defines_cannot_be_created_or_deleted() {
    let dz = Emulator::new();
    let domain = dz.available_domain("managed-form-type-ownership").await;
    let project = dz.project(&domain, "ownership owner").await;

    for case in managed_cases() {
        let expected_message = format!(
            "The form type {} is defined by Amazon DataZone, so it cannot be created or \
             deleted.",
            case.name
        );
        let created = dz
            .call(
                "POST",
                &format!("/v2/domains/{domain}/form-types"),
                Some(json!({
                    "name": case.name,
                    "model": { "smithy": format!("structure {} {{\n  mine: String\n}}", case.structure) },
                    "owningProjectIdentifier": project,
                })),
            )
            .await;
        assert_eq!(
            (
                created.status,
                created.error_code.as_str(),
                created.s("message")
            ),
            (409, "ConflictException", expected_message.clone()),
            "case {:?}: CreateFormType on a service-defined name must be refused, got {} {:?}",
            case.name,
            created.status,
            created.body
        );

        let deleted = dz
            .call(
                "DELETE",
                &format!("/v2/domains/{domain}/form-types/{}", case.name),
                None,
            )
            .await;
        assert_eq!(
            (
                deleted.status,
                deleted.error_code.as_str(),
                deleted.s("message")
            ),
            (409, "ConflictException", expected_message),
            "case {:?}: DeleteFormType on a service-defined name must be refused, got {} {:?}",
            case.name,
            deleted.status,
            deleted.body
        );

        // Neither refusal touched the store: the service's own model is still what the
        // read reports, at the revision it was registered with.
        let got = dz
            .call(
                "GET",
                &format!("/v2/domains/{domain}/form-types/{}", case.name),
                None,
            )
            .await;
        assert_eq!(
            (got.status, got.s("revision")),
            (200, "1".to_string()),
            "case {:?}: the refused calls must leave the form type as it was, got {} {:?}",
            case.name,
            got.status,
            got.body
        );
        assert!(
            model_smithy(&got).contains(&format!("structure {} {{", case.structure))
                && !model_smithy(&got).contains("mine: String"),
            "case {:?}: the refused create must not have replaced the model, got {:?}",
            case.name,
            model_smithy(&got)
        );
    }
}

#[tokio::test]
async fn a_qualified_name_the_service_does_not_define_is_a_caller_owned_form_type() {
    let dz = Emulator::new();
    let domain = dz.available_domain("managed-namespace-boundary").await;
    let project = dz.project(&domain, "boundary owner").await;

    // The rows differ along the form of the name: in the service's namespace but not one
    // of the types it defines, in another namespace, and unqualified.
    for name in [
        "amazon.datazone.CallerQualifiedForm",
        "com.example.CallerForm",
        "CallerForm",
    ] {
        let created = dz
            .call(
                "POST",
                &format!("/v2/domains/{domain}/form-types"),
                Some(json!({
                    "name": name,
                    "model": { "smithy": "structure CallerForm {\n  id: String\n}" },
                    "owningProjectIdentifier": project,
                })),
            )
            .await;
        // A name in another namespace is not a legal `FormTypeName` at all, so only the
        // two the pattern admits are created; whichever the service accepts, it is the
        // CALLER's form type, owned by the caller's project.
        if created.status == 201 {
            let got = dz
                .call("GET", &format!("/v2/domains/{domain}/form-types/{name}"), None)
                .await;
            assert_eq!(
                (got.status, got.s("owningProjectId")),
                (200, project.clone()),
                "case {name:?}: a caller-created form type is owned by its project, got {} {:?}",
                got.status,
                got.body
            );
            let deleted = dz
                .call("DELETE", &format!("/v2/domains/{domain}/form-types/{name}"), None)
                .await;
            assert_eq!(
                deleted.status, 204,
                "case {name:?}: a caller's own form type is deletable, got {} {:?}",
                deleted.status, deleted.body
            );
        } else {
            assert_eq!(
                (created.status, created.error_code.as_str()),
                (400, "ValidationException"),
                "case {name:?}: expected either a create or a constraint refusal, got {} {:?}",
                created.status,
                created.body
            );
        }
    }
}

#[tokio::test]
async fn a_data_point_may_name_a_form_type_the_service_defines_at_the_revision_it_reports() {
    let dz = Emulator::new();
    let domain = dz.available_domain("managed-form-type-series").await;
    let project = dz.project(&domain, "series owner").await;
    let asset = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "quality tracked table",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        asset.status, 201,
        "creating the asset: expected 201, got {} {:?}",
        asset.status, asset.body
    );
    let asset_id = asset.s("id");

    // The revision the catalog serves is the one a post may pin: a client reads it from
    // GetFormType and then names it, which is the flow the managed types exist for.
    let managed = "amazon.datazone.DataQualityResultFormType";
    let read = dz
        .call("GET", &format!("/v2/domains/{domain}/form-types/{managed}"), None)
        .await;
    let revision = read.s("revision");
    let points = format!(
        "/v2/domains/{domain}/entities/ASSET/{asset_id}/time-series-data-points"
    );
    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({
                "forms": [{
                    "formName": "qualityReport",
                    "typeIdentifier": managed,
                    "typeRevision": revision,
                    "timestamp": SERIES_INSTANT,
                    "content": "{\"passingPercentage\":100,\"evaluationsCount\":2}",
                }],
            })),
        )
        .await;
    assert_eq!(
        posted.status, 201,
        "posting a point of {managed:?} at revision {revision:?}: expected 201, got {} {:?}",
        posted.status, posted.body
    );
    assert_eq!(
        posted
            .body
            .get("forms")
            .and_then(Value::as_array)
            .and_then(|forms| forms.first())
            .map(|form| (
                form.get("typeIdentifier").and_then(Value::as_str).unwrap_or("<absent>"),
                form.get("typeRevision").and_then(Value::as_str).unwrap_or("<absent>"),
            )),
        Some((managed, revision.as_str())),
        "posting a point of {managed:?}: expected the form bound to the revision read, got {:?}",
        posted.body
    );

    // A revision the managed type does not have is refused, so the acceptance above is
    // the stored revision being read rather than anything being taken on trust.
    let wrong = dz
        .call(
            "POST",
            &points,
            Some(json!({
                "forms": [{
                    "formName": "qualityReportTwo",
                    "typeIdentifier": managed,
                    "typeRevision": "7",
                    "timestamp": SERIES_INSTANT,
                    "content": "{}",
                }],
            })),
        )
        .await;
    assert_eq!(
        (wrong.status, wrong.error_code.as_str()),
        (400, "ValidationException"),
        "pinning a revision {managed:?} does not have must be refused, got {} {:?}",
        wrong.status,
        wrong.body
    );
}
