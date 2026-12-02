// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation READ puts on the wire, end to end over the awsQuery envelope.
//!
//! Four rules, each with its own table, all about the SHAPE of a successful response rather
//! than about one operation's logic:
//!
//! 1. **The rollback flags a stack reports are the ones its request stated.**
//!    `Stack$DisableRollback` and `DeploymentConfig$DisableRollback` report the flag the
//!    request that deployed onto the stack STATED ("Boolean to enable or disable rollback on
//!    stack creation failures"), so a create that named the failure ACTION instead — which
//!    only spells the same behaviour — reports `false`, and the two members never disagree.
//!    Read through the account-wide listing (`DescribeStacks` with no `StackName`), which is
//!    where a client comparing a whole account's stacks reads them.
//!
//! 2. **A generated-template response reports its ARN and its name twice.** The service
//!    writes a generated template's ARN as the modelled `GeneratedTemplateId`, "the Amazon
//!    Resource Name (ARN) of the generated template", and again as `Arn`; where the response
//!    reports the record's name as `GeneratedTemplateName`, it writes that name again as
//!    `Name`. It holds wherever a response carries either member — the create, the update,
//!    the full read and the summary a listing reports.
//!
//! 3. **A URL a response hands a caller to fetch later is query-signed on the endpoint this
//!    emulator is SERVED at.** `EstimateTemplateCost` answers the address of the estimate it
//!    saved, so the rows drive several bases through one request path: an address that named
//!    a fixed host would pass against only one of them, and a client following it would
//!    leave the emulated environment.
//!
//! 4. **`Warnings` is a structure carrying its `UnrecognizedResourceTypes` list.** A call
//!    that asked for unrecognized types to be treated as warnings is answered the structure
//!    with that list inside it — as an empty element where the template declares no
//!    unrecognized type, so a reader expecting a list never finds a bare scalar there.
//!
//! The rows of each table differ along what its rule generalises over — which member of the
//! request stated the flag, how many resources a generated template covers, the base the
//! emulator is served at, whether the template declares an unrecognized type — rather than
//! along one recorded case.

use serde_json::json;

use service_com_amazonaws_cloudformation_cloudformation::state::generated_template as generated;
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter, UNSERVED_URL_BASE};

use crate::generated_templates::{
    create_generated_template, describe_generated_template, listed_members,
    wait_for_the_generation, ListedResource,
};
use crate::stack_lifecycle::{
    call, create_stack, list_members, member, router, wait_for_the_transition, xml_blocks,
    xml_text, xml_texts,
};
use crate::stack_resources::is_iso8601_instant;

/// A template declaring one resource, for a stack whose create is about the rollback flag it
/// stated and nothing else.
const ONE_RESOURCE: &str = r#"{"Resources":{"Topic":{"Type":"AWS::SNS::Topic"}}}"#;

/// One row of the rollback-flag table: how the create stated what it wanted, and the flag the
/// stack reports afterwards.
struct RollbackRow {
    case: &'static str,
    /// The members the create carries beside the stack name and the template.
    stated: &'static [(&'static str, &'static str)],
    /// What `Stack$DisableRollback` and `DeploymentConfig$DisableRollback` must both report.
    reported: &'static str,
}

/// The rows: every way a create can state the flag, state the ACTION that spells it, or state
/// neither.
const ROLLBACK_ROWS: &[RollbackRow] = &[
    RollbackRow {
        case: "a create that stated neither the flag nor an action",
        stated: &[],
        reported: "false",
    },
    RollbackRow {
        case: "a create that stated the flag true",
        stated: &[("DisableRollback", "true")],
        reported: "true",
    },
    RollbackRow {
        case: "a create that stated the flag false",
        stated: &[("DisableRollback", "false")],
        reported: "false",
    },
    RollbackRow {
        case: "a create that stated the flag true in its deployment configuration",
        stated: &[("DeploymentConfig.DisableRollback", "true")],
        reported: "true",
    },
    RollbackRow {
        // "DO_NOTHING … This is equivalent to specifying true for the DisableRollback
        // parameter" says what the ACTION does, not that the request stated the flag.
        case: "a create that stated the DO_NOTHING failure action",
        stated: &[("OnFailure", "DO_NOTHING")],
        reported: "false",
    },
    RollbackRow {
        case: "a create that stated the ROLLBACK failure action",
        stated: &[("OnFailure", "ROLLBACK")],
        reported: "false",
    },
];

/// The `<member>` of the account-wide listing that reports `name`.
fn listed_stack(case: &str, body: &str, name: &str) -> String {
    list_members(body, "Stacks")
        .into_iter()
        .find(|entry| xml_text(entry, "StackName").as_deref() == Some(name))
        .unwrap_or_else(|| panic!("case {case:?}: expected {name:?} in the listing, got {body}"))
}

/// The deployment mode every stack of this suite runs in, which is the documented default for
/// a request that names none: `DeploymentConfig$Mode` "STANDARD … This is the default. You do
/// not need to specify this value explicitly."
const STANDARD_MODE: &str = "STANDARD";

#[tokio::test]
async fn the_rollback_flags_a_listed_stack_reports_are_the_ones_its_request_stated() {
    let router = router();

    for (index, row) in ROLLBACK_ROWS.iter().enumerate() {
        let name = format!("rollback-flag-{index}");
        let stated: Vec<(String, String)> = row
            .stated
            .iter()
            .map(|(key, value)| member(key, value))
            .collect();
        let (status, body) = create_stack(&router, &name, ONE_RESOURCE, &stated).await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateStack answered {status} with {body}",
            row.case
        );
    }

    // The flag is the request's own statement, so it reads the same while the create is still
    // in flight and once the clock has settled it. Both reads go through the ACCOUNT-WIDE
    // listing, which names no stack and so reports every one of them.
    for settled in [false, true] {
        if settled {
            wait_for_the_transition().await;
        }
        let (status, body) = call(&router, "DescribeStacks", &[]).await;
        assert_eq!(
            status, 200,
            "case \"the account listing\" (settled {settled}): expected 200, got {status} \
             with {body}"
        );
        assert_eq!(
            list_members(&body, "Stacks").len(),
            ROLLBACK_ROWS.len(),
            "case \"the account listing\" (settled {settled}): expected every stack, got {body}"
        );
        for (index, row) in ROLLBACK_ROWS.iter().enumerate() {
            let case = row.case;
            let name = format!("rollback-flag-{index}");
            let entry = listed_stack(case, &body, &name);
            assert_eq!(
                xml_text(&entry, "DisableRollback").as_deref(),
                Some(row.reported),
                "case {case:?} (settled {settled}): expected DisableRollback {:?}, got {entry}",
                row.reported
            );
            let config = xml_blocks(&entry, "DeploymentConfig")
                .into_iter()
                .next()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a DeploymentConfig, got {entry}")
                });
            assert_eq!(
                xml_text(&config, "DisableRollback").as_deref(),
                Some(row.reported),
                "case {case:?} (settled {settled}): expected the deployment configuration to \
                 report {:?} too, got {config}",
                row.reported
            );
            assert_eq!(
                xml_text(&config, "Mode").as_deref(),
                Some(STANDARD_MODE),
                "case {case:?} (settled {settled}): expected the default mode, got {config}"
            );
            assert_iso8601_instant(case, &entry, "CreationTime");
        }
    }
}

/// One row of the generated-template table: a record to create, and how it is created.
struct GeneratedRow {
    case: &'static str,
    /// The resources the request lists itself, which is what the record covers.
    listed: &'static [ListedResource],
}

/// The rows: a record covering no resource, one, and two — the listing's own projection is the
/// same whatever the record holds, and so is the identity it reports.
const GENERATED_ROWS: &[GeneratedRow] = &[
    GeneratedRow {
        case: "a record covering no resource",
        listed: &[],
    },
    GeneratedRow {
        case: "a record covering one listed resource",
        listed: &[ListedResource {
            resource_type: "AWS::SNS::Topic",
            logical_resource_id: "NamedTopic",
            identifier_key: "TopicArn",
            identifier_value: "arn:aws:sns:us-east-1:000000000000:a-named-topic",
        }],
    },
    GeneratedRow {
        case: "a record covering two listed resources",
        listed: &[
            ListedResource {
                resource_type: "AWS::S3::Bucket",
                logical_resource_id: "NamedBucket",
                identifier_key: "BucketName",
                identifier_value: "a-named-bucket",
            },
            ListedResource {
                resource_type: "AWS::DynamoDB::Table",
                logical_resource_id: "NamedTable",
                identifier_key: "TableName",
                identifier_value: "a-named-table",
            },
        ],
    },
];

/// Assert that a response reports the record's identity BOTH ways: the modelled member, and
/// the one the service writes beside it carrying the same value.
///
/// `name` is the record's name for a response that reports it at all — the outputs of the
/// create and the update carry the ARN alone, so there is no name member in them to report
/// twice.
fn assert_identity(case: &str, scope: &str, body: &str, arn: &str, name: Option<&str>) {
    let mut expected: Vec<(&str, &str)> = vec![("GeneratedTemplateId", arn), ("Arn", arn)];
    if let Some(name) = name {
        expected.push(("GeneratedTemplateName", name));
        expected.push(("Name", name));
    }
    for (member_name, value) in expected {
        assert_eq!(
            xml_text(body, member_name).as_deref(),
            Some(value),
            "case {case:?} ({scope}): expected {member_name} {value:?}, got {body}"
        );
    }
    if name.is_none() {
        assert_eq!(
            xml_text(body, "Name"),
            None,
            "case {case:?} ({scope}): a response reporting no name member reports no Name \
             either, got {body}"
        );
    }
}

#[tokio::test]
async fn every_generated_template_response_reports_the_records_arn_and_name() {
    let router = router();

    let mut names: Vec<String> = Vec::new();
    let mut arns: Vec<String> = Vec::new();
    for (index, row) in GENERATED_ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("named-template-{index}");
        let mut extra: Vec<(String, String)> = Vec::new();
        for (position, listed) in row.listed.iter().enumerate() {
            extra.extend(listed_members(position, listed));
        }
        let (status, body) = create_generated_template(&router, &name, &extra).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateGeneratedTemplate answered {status} with {body}"
        );
        let arn = xml_text(&body, "GeneratedTemplateId")
            .unwrap_or_else(|| panic!("case {case:?}: expected a GeneratedTemplateId, got {body}"));
        // The create's own answer reports the ARN both ways.
        assert_identity(case, "the create", &body, &arn, None);
        names.push(name);
        arns.push(arn);
    }

    // Past the due instant every generation has concluded, so the listing reports settled
    // records: the reason a concluded generation carries is the one the service words it with.
    wait_for_the_generation().await;
    let (status, body) = call(&router, "ListGeneratedTemplates", &[]).await;
    assert_eq!(
        status, 200,
        "case \"the listing\": ListGeneratedTemplates answered {status} with {body}"
    );
    let summaries = list_members(&body, "Summaries");
    assert_eq!(
        summaries.len(),
        GENERATED_ROWS.len(),
        "case \"the listing\": expected every record, got {body}"
    );
    for (index, row) in GENERATED_ROWS.iter().enumerate() {
        let case = row.case;
        let summary = summaries
            .iter()
            .find(|entry| xml_text(entry, "GeneratedTemplateName").as_deref() == Some(&names[index]))
            .unwrap_or_else(|| panic!("case {case:?}: expected {} listed, got {body}", names[index]));
        assert_identity(
            case,
            "the listing",
            summary,
            &arns[index],
            Some(&names[index]),
        );
        assert_eq!(
            xml_text(summary, "Status").as_deref(),
            Some(generated::status::COMPLETE),
            "case {case:?}: expected the concluded generation's status, got {summary}"
        );
        assert_eq!(
            xml_text(summary, "StatusReason").as_deref(),
            Some(GENERATION_CONCLUDED),
            "case {case:?}: expected the concluded generation's reason, got {summary}"
        );
        for reported in ["CreationTime", "LastUpdatedTime"] {
            assert_iso8601_instant(case, summary, reported);
        }

        // The full read reports the same identity, both ways, as does the update that starts
        // a new generation over the same record.
        let (status, described) = describe_generated_template(&router, &names[index]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeGeneratedTemplate answered {status} with {described}"
        );
        assert_identity(
            case,
            "the full read",
            &described,
            &arns[index],
            Some(&names[index]),
        );
        assert_eq!(
            xml_text(&described, "StatusReason").as_deref(),
            Some(GENERATION_CONCLUDED),
            "case {case:?}: expected the full read to report the same reason, got {described}"
        );

        let (status, updated) = call(
            &router,
            "UpdateGeneratedTemplate",
            &[member("GeneratedTemplateName", &names[index])],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateGeneratedTemplate answered {status} with {updated}"
        );
        assert_identity(case, "the update", &updated, &arns[index], None);
    }
}

/// The fraction of a reported instant, for the assertion that an instant is reported as the
/// ISO-8601 date-time its modelled `timestamp` type is rendered as.
fn assert_iso8601_instant(case: &str, body: &str, member_name: &str) {
    let instant = xml_text(body, member_name)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member_name}, got {body}"));
    assert!(
        is_iso8601_instant(&instant),
        "case {case:?}: expected {member_name} as an ISO-8601 instant, got {instant:?}"
    );
}

/// The fixed text the service words a CONCLUDED generation's `StatusReason` with, as the
/// recording carries it: the wording is a requirement of the member, so it is stated here as
/// the expectation rather than read back out of the constant the implementation reports.
const GENERATION_CONCLUDED: &str = "All resources complete";

/// The bases the estimate's URL is read on: the unserved default, a loopback address with a
/// port, a bracketed IPv6 address, and a named host — every form the emulator can be reached
/// at.
const SERVED_BASES: &[&str] = &[
    UNSERVED_URL_BASE,
    "https://127.0.0.1:9297",
    "https://[::1]:8443",
    "https://cloudformation.test.invalid",
];

/// The emulator served at `base`, which is what `ctx.endpoint()` answers and so what an
/// address a handler PUBLISHES is built from.
fn router_served_at(base: &str) -> MultiServiceRouter {
    let mut router = router();
    router.set_url_base(
        EndpointUrl::parse(base).unwrap_or_else(|| panic!("{base:?} is a usable emulator base")),
    );
    router
}

/// The DECODED value of one query parameter of `url`, or `None` where the URL carries none
/// under that name.
///
/// A signed URL carries the signing fields beside the parameter the handler named, in the
/// canonical order the signature is computed over, so the value is read by NAME rather than by
/// position — through `form_urlencoded`, the parser behind the `url` crate, which this crate's
/// tests already build a form body with, so nothing here hand-rolls percent-coding.
///
/// Shared with `estimate_template_cost.rs`, which reads the same URL's estimate id, so the two
/// suites cannot disagree about how a published URL is taken apart.
pub(crate) fn query_value(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

#[tokio::test]
async fn the_estimate_url_is_published_on_the_endpoint_the_emulator_is_served_at() {
    // Two templates, so the rows vary what is estimated as well as where the estimate is
    // read: the address is the emulator's whatever the template declares.
    let templates = [
        (
            "one resource",
            json!({"Resources": {"Topic": {"Type": "AWS::SNS::Topic"}}}).to_string(),
        ),
        (
            "two resources and a parameter",
            json!({
                "Parameters": {"Size": {"Type": "String", "Default": "small"}},
                "Resources": {
                    "Bucket": {"Type": "AWS::S3::Bucket"},
                    "Table": {"Type": "AWS::DynamoDB::Table"}
                }
            })
            .to_string(),
        ),
    ];

    for base in SERVED_BASES {
        let router = router_served_at(base);
        for (declared, template) in &templates {
            let case = format!("{declared} estimated on {base}");
            let (status, body) = call(
                &router,
                "EstimateTemplateCost",
                &[member("TemplateBody", template)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: EstimateTemplateCost answered {status} with {body}"
            );
            let url = xml_text(&body, "Url")
                .unwrap_or_else(|| panic!("case {case:?}: expected a Url, got {body}"));
            let expected_prefix = format!("{base}/estimate?");
            assert!(
                url.starts_with(&expected_prefix),
                "case {case:?}: expected a URL under {expected_prefix:?}, got {url:?}"
            );
            // A URL a caller FETCHES later is query-signed, so following it reaches this
            // emulator rather than being refused unauthenticated at its door.
            assert!(
                url.contains("X-Amz-Signature="),
                "case {case:?}: expected a query-signed URL, got {url:?}"
            );
            let estimate = query_value(&url, "id")
                .unwrap_or_else(|| panic!("case {case:?}: expected an id query, got {url:?}"));
            let digits = estimate.strip_prefix("cloudformation/").unwrap_or_else(|| {
                panic!("case {case:?}: expected the estimate id's producer segment, got {estimate:?}")
            });
            assert!(
                digits.len() == 40
                    && digits
                        .chars()
                        .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase()),
                "case {case:?}: expected the estimate's own hexadecimal id, got {estimate:?}"
            );
        }
    }
}

/// One row of the warnings table: a template, and the unrecognized types a configured summary
/// of it names.
struct WarningRow {
    case: &'static str,
    /// The `Resources` section, as the row declares it.
    resources: &'static str,
    /// The types the catalogue does not recognise, in the order the summary reports them.
    unrecognized: &'static [&'static str],
}

/// The rows: a template of recognised types only, one declaring a single unrecognized type,
/// and one declaring two — so the structure is asserted with an empty list and with a full
/// one.
const WARNING_ROWS: &[WarningRow] = &[
    WarningRow {
        case: "a template of recognised types only",
        resources: r#"{"Bucket":{"Type":"AWS::S3::Bucket"},"Topic":{"Type":"AWS::SNS::Topic"}}"#,
        unrecognized: &[],
    },
    WarningRow {
        case: "a template declaring one unrecognized type",
        resources: r#"{"Mystery":{"Type":"AWS::Nonesuch::Thing"}}"#,
        unrecognized: &["AWS::Nonesuch::Thing"],
    },
    WarningRow {
        case: "a template declaring two unrecognized types",
        resources: r#"{
            "Mystery":{"Type":"AWS::Nonesuch::Thing"},
            "Private":{"Type":"Example::Private::Resource"},
            "Known":{"Type":"AWS::SNS::Topic"}
        }"#,
        unrecognized: &["AWS::Nonesuch::Thing", "Example::Private::Resource"],
    },
];

#[tokio::test]
async fn the_warnings_a_configured_summary_reports_carry_the_unrecognized_types_list() {
    let router = router();
    for row in WARNING_ROWS {
        let case = row.case;
        let template = format!(r#"{{"Resources":{}}}"#, row.resources);
        let (status, body) = call(
            &router,
            "GetTemplateSummary",
            &[
                member("TemplateBody", &template),
                member(
                    "TemplateSummaryConfig.TreatUnrecognizedResourceTypesAsWarnings",
                    "true",
                ),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetTemplateSummary answered {status} with {body}"
        );
        let warnings = xml_blocks(&body, "Warnings")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected a Warnings member, got {body}"));
        // The member is a STRUCTURE: the list it is the warnings of is inside it, as an empty
        // element where there is no unrecognized type to name.
        let listed = xml_blocks(&warnings, "UnrecognizedResourceTypes")
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an UnrecognizedResourceTypes element, got {warnings}")
            });
        assert_eq!(
            xml_texts(&listed, "member"),
            row.unrecognized
                .iter()
                .map(|value| (*value).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the unrecognized types as the warnings' list, got {warnings}"
        );
    }

    // A call that asked for nothing is answered no warnings at all, which is what lets a
    // caller tell "warnings not produced" from "no unrecognized type".
    let case = "a summary the request asked no warnings of";
    let (status, body) = call(
        &router,
        "GetTemplateSummary",
        &[member(
            "TemplateBody",
            r#"{"Resources":{"Topic":{"Type":"AWS::SNS::Topic"}}}"#,
        )],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetTemplateSummary answered {status} with {body}"
    );
    assert!(
        xml_blocks(&body, "Warnings").is_empty(),
        "case {case:?}: expected no Warnings member, got {body}"
    );
}
