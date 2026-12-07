// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FIXED catalog text a connection-type read answers with.
//!
//! The rule under test: where the content of a member of a connection-type descriptor is
//! fixed for the KEY it is addressed by — carrying no part taken from the request or from the
//! store — a read answers the catalog's published text for that key and composes none of its
//! own. So the placement properties are described by the member of
//! `PhysicalConnectionRequirements` each one is keyed by, an ARN-valued property publishes the
//! one ARN form the catalog states for every such property, and the role a connection reaches
//! its source as is published for every type reached by REST requests — a connector the
//! service ships and one `RegisterConnectionType` wrote alike. The capability flags follow the
//! same split: the catalog publishes three for every type it serves, and whether a connector
//! RETRIEVES the resources of its source is stated by a registration's own REST configuration,
//! so it is published for a registered connector and for nothing else.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: the kind of connection type the key
//! is reported for (a SaaS source read over the vendor's API, a relational engine, a record
//! stream, an Amazon Web Services service, a VPC path, a registered REST connector), which map
//! of the document the key lives in, and — for the ARN form — the partition, the region field,
//! the account field, the resource type and the path of the ARN matched against the published
//! pattern.

use std::collections::BTreeSet;

use regex::Regex;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok};

/// A connection type this account registers, whose name carries the prefix a registration
/// must name its type with (`RegisterConnectionTypeRequest$ConnectionType`).
const REGISTERED_TYPE: &str = "REST-catalog-text";

/// The one protocol a custom connector may be registered with: the single value of the
/// modelled `IntegrationType` enum (`smithy_query shape=IntegrationType`).
const INTEGRATION_TYPE: &str = "REST";

/// The members of `PhysicalConnectionRequirements` a placement is keyed by
/// (`smithy_query shape=PhysicalConnectionRequirements`), which is also the text the catalog
/// describes each placement with.
const PLACEMENT_KEYS: [&str; 3] = ["SubnetId", "SecurityGroupIdList", "AvailabilityZone"];

/// The key a create names the role a connection reaches its source as under: the value of the
/// modelled `ConnectionPropertyKey` enum for a role.
const ROLE_ARN_KEY: &str = "ROLE_ARN";

/// The prose the catalog publishes for that role.
const ROLE_ARN_DESCRIPTION: &str = "Specify an IAM role from your account that will be used \
                                    to access AWS Secret Manager and assign IP if VPC is \
                                    specified.";

/// The label it publishes for it: the kind of role the value names.
const ROLE_ARN_DISPLAY_NAME: &str = "IAM service role";

/// The capability flags the catalog publishes for every connection type it serves.
const CATALOG_CAPABILITY_FLAGS: [&str; 3] = [
    "SupportsCatalogFederation",
    "SupportsCustomHttpProxy",
    "SupportsServiceManagedAuthorization",
];

/// The flag a registration states, which the catalog publishes for no connector of its own.
const REGISTERED_ONLY_FLAG: &str = "SupportsResourceRetrieval";

/// Read one connection type's options, which must be answered.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Register the custom REST connector every suite here reads back, so each rule is asserted on
/// a type an account registered beside the connectors the service ships.
async fn given_registration(router: &MultiServiceRouter) {
    ok(
        router,
        "RegisterConnectionType",
        &json!({
            "ConnectionType": REGISTERED_TYPE,
            "IntegrationType": INTEGRATION_TYPE,
            "Description": "A REST connector registered to read the catalog text back.",
            "ConnectionProperties": {
                "Url": { "Name": "InstanceUrl", "Required": true, "PropertyType": "USER_INPUT" }
            },
            "ConnectorAuthenticationConfiguration": { "AuthenticationTypes": ["BASIC"] },
            "RestConfiguration": {
                "GlobalSourceConfiguration": { "RequestMethod": "GET", "RequestPath": "/v1" }
            }
        }),
    )
    .await;
}

/// The kinds of connection type every placement is read on: one per family the service reaches
/// a source by, so the text is asserted on types the recorded call never asked about.
const PLACEMENT_ROWS: [(&str, &str); 6] = [
    ("a SaaS source read over the vendor's API", "ADOBEANALYTICS"),
    ("a relational engine reached over JDBC", "POSTGRESQL"),
    ("a record stream", "KAFKA"),
    ("an Amazon Web Services service", "TIMESTREAM"),
    ("a VPC path, which is nothing but its placement", "NETWORK"),
    ("a registered REST connector", REGISTERED_TYPE),
];

/// Each placement property is described by the member of `PhysicalConnectionRequirements` it is
/// keyed by, and labelled with that same member, whichever kind of connection type reports it:
/// the catalog describes a placement by naming it rather than with prose about it.
#[tokio::test]
async fn every_placement_is_described_by_the_member_it_is_keyed_by() {
    let router = emulator();
    given_registration(&router).await;

    for (case, connection_type) in PLACEMENT_ROWS {
        let read = describe(&router, connection_type).await;
        let placements = &read["PhysicalConnectionRequirements"];
        assert_eq!(
            placements
                .as_object()
                .map(|members| members.keys().map(String::as_str).collect::<BTreeSet<&str>>())
                .unwrap_or_default(),
            PLACEMENT_KEYS.into_iter().collect::<BTreeSet<&str>>(),
            "case {case:?}: expected the placement keys {PLACEMENT_KEYS:?}, got {placements}"
        );
        for key in PLACEMENT_KEYS {
            let descriptor = &placements[key];
            assert_eq!(
                descriptor.get("Description").and_then(Value::as_str),
                Some(key),
                "case {case:?}: expected {key} to be described by its own member name, got \
                 {descriptor}"
            );
            assert_eq!(
                descriptor.get("DisplayName").and_then(Value::as_str),
                Some(key),
                "case {case:?}: expected {key} to be labelled by its own member name, got \
                 {descriptor}"
            );
        }
    }
}

/// One ARN matched against the form a read published, and whether that form admits it.
struct ArnRow {
    case: &'static str,
    value: &'static str,
    admitted: bool,
}

/// The ARNs the published form is matched against: every partition the catalog admits, each
/// shape of the region and account fields, a resource carrying a path, and values no ARN of an
/// IAM resource is written as.
const ROLE_ARN_ROWS: &[ArnRow] = &[
    ArnRow {
        case: "a role of the commercial partition",
        value: "arn:aws:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role of the China partition",
        value: "arn:aws-cn:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role of the GovCloud partition",
        value: "arn:aws-us-gov:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role of a sovereign partition",
        value: "arn:aws-eusc:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role of an isolated partition",
        value: "arn:aws-iso-e:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role carrying a path",
        value: "arn:aws:iam::000000000000:role/service-role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role ARN naming no account",
        value: "arn:aws:iam:::role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "a role ARN carrying a stated region field",
        value: "arn:aws:iam:us-east-1:000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    ArnRow {
        case: "the ARN of another IAM resource of the account",
        value: "arn:aws:iam::000000000000:user/analyst",
        admitted: true,
    },
    ArnRow {
        case: "an IAM ARN in no partition the catalog names",
        value: "arn:aws-nowhere:iam::000000000000:role/GlueConnectorRole",
        admitted: false,
    },
    ArnRow {
        case: "the ARN of another service's resource",
        value: "arn:aws:s3:::warehouse",
        admitted: false,
    },
    ArnRow {
        case: "the bare name of a role",
        value: "GlueConnectorRole",
        admitted: false,
    },
];

/// The role property publishes ONE ARN form wherever it is reported, and that form admits every
/// ARN of an IAM resource the service admits — a role carrying a path, one whose region field
/// is stated, one naming no account — and nothing written in another form.
///
/// The pattern is read off the answer and the rows are matched against it, so what is asserted
/// is the published form rather than a copy of it kept here.
#[tokio::test]
async fn the_published_role_form_admits_every_iam_arn_the_service_admits() {
    let router = emulator();
    given_registration(&router).await;

    for (case, connection_type) in [
        ("a registered REST connector", REGISTERED_TYPE),
        ("a SaaS source read over the vendor's API", "ADOBEANALYTICS"),
        ("an Amazon Web Services service", "TIMESTREAM"),
    ] {
        let read = describe(&router, connection_type).await;
        let descriptor = &read["ConnectionProperties"][ROLE_ARN_KEY];
        let validations = descriptor
            .get("Validations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            validations.len(),
            1,
            "case {case:?}: expected one form for the role's value, got {descriptor}"
        );
        let patterns = validations[0]
            .get("Patterns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            patterns.len(),
            1,
            "case {case:?}: expected the form to be one pattern, got {}",
            validations[0]
        );
        let published = patterns[0].as_str().unwrap_or_default().to_string();
        let pattern = Regex::new(&published).unwrap_or_else(|error| {
            panic!("case {case:?}: expected a pattern, got {published:?} ({error})")
        });
        for row in ROLE_ARN_ROWS {
            let value = row.value;
            assert_eq!(
                pattern.is_match(value),
                row.admitted,
                "case {case:?}/{}: expected the published form {published:?} to {} {value:?}, \
                 got the opposite",
                row.case,
                if row.admitted { "admit" } else { "reject" }
            );
        }
    }
}

/// A connection reached by REST requests reaches its source, and the secret holding its
/// credentials, as a ROLE — so the role is a property of the create for every such type, a
/// connector the service ships and one an account registered alike, published with the
/// catalog's own prose and label.
#[tokio::test]
async fn the_role_a_rest_reached_connection_is_created_with_is_published_for_every_such_type() {
    let router = emulator();
    given_registration(&router).await;

    for (case, connection_type) in [
        ("a registered REST connector", REGISTERED_TYPE),
        ("a SaaS source read over the vendor's API", "ADOBEANALYTICS"),
        ("a SaaS source reached with a vendor token", "DATADOG"),
        ("an Amazon Web Services service", "TIMESTREAM"),
    ] {
        let read = describe(&router, connection_type).await;
        let descriptor = &read["ConnectionProperties"][ROLE_ARN_KEY];
        assert_eq!(
            descriptor.get("Name").and_then(Value::as_str),
            Some(ROLE_ARN_KEY),
            "case {case:?}: expected the role descriptor to be named by its key, got \
             {descriptor}"
        );
        assert_eq!(
            descriptor.get("Description").and_then(Value::as_str),
            Some(ROLE_ARN_DESCRIPTION),
            "case {case:?}: expected the published prose for the role, got {descriptor}"
        );
        assert_eq!(
            descriptor.get("DisplayName").and_then(Value::as_str),
            Some(ROLE_ARN_DISPLAY_NAME),
            "case {case:?}: expected the published label for the role, got {descriptor}"
        );
    }
}

/// Every brief the listing reports, keyed by the type it is about: the listing pages, so the
/// pages are walked to exhaustion rather than asked for one page and trusted.
async fn briefs_of(router: &MultiServiceRouter) -> std::collections::BTreeMap<String, Value> {
    let mut briefs = std::collections::BTreeMap::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let page = ok(router, "ListConnectionTypes", &request).await;
        for brief in page["ConnectionTypes"].as_array().cloned().unwrap_or_default() {
            let Some(connection_type) = brief["ConnectionType"].as_str() else {
                continue;
            };
            briefs.insert(connection_type.to_string(), brief.clone());
        }
        token = page["NextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return briefs;
        }
    }
}

/// The flags a read publishes are the catalog's three for a connector the service SHIPS, whose
/// read and brief therefore carry the same capability document; a connector an account
/// REGISTERED carries one flag more, the one its own REST configuration states.
#[tokio::test]
async fn the_resource_retrieval_flag_is_published_for_a_registered_connector_alone() {
    let router = emulator();
    given_registration(&router).await;
    let briefs = briefs_of(&router).await;

    for (case, connection_type) in [
        ("a registered REST connector", REGISTERED_TYPE),
        ("a SaaS source read over the vendor's API", "ADOBEANALYTICS"),
        ("a relational engine reached over JDBC", "POSTGRESQL"),
        ("a VPC path", "NETWORK"),
    ] {
        let registered = connection_type == REGISTERED_TYPE;
        let read = describe(&router, connection_type).await;
        let capabilities = &read["Capabilities"];
        let published: BTreeSet<&str> = capabilities
            .as_object()
            .map(|members| {
                members
                    .keys()
                    .map(String::as_str)
                    .filter(|member| member.starts_with("Supports"))
                    .collect()
            })
            .unwrap_or_default();
        let expected: BTreeSet<&str> = CATALOG_CAPABILITY_FLAGS
            .into_iter()
            .chain(registered.then_some(REGISTERED_ONLY_FLAG))
            .collect();
        assert_eq!(
            published, expected,
            "case {case:?}: expected the flags {expected:?}, got {capabilities}"
        );

        let brief = briefs.get(connection_type).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a brief for every type the service serves, got {:?}",
                briefs.keys().collect::<Vec<&String>>()
            )
        });
        let listed = &brief["Capabilities"];
        assert!(
            listed.get(REGISTERED_ONLY_FLAG).is_none(),
            "case {case:?}: expected no {REGISTERED_ONLY_FLAG} in a brief, got {listed}"
        );
        if !registered {
            assert_eq!(
                listed, capabilities,
                "case {case:?}: expected the brief to carry the capability document the read \
                 carries, got {listed}"
            );
        }
    }
}
