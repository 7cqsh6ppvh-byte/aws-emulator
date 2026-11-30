// SPDX-License-Identifier: CC0-1.0

//! `DescribeConnectionType`: the `AuthenticationType` descriptor of a connection type's
//! catalog entry.
//!
//! RULE: the `AuthenticationType` property the catalog publishes is one property — which
//! type of authentication a connection of the type is created with — so its descriptor is
//! the same for every connection type: the property named `AuthenticationType`, required,
//! supplied by the caller, described as "Authentication type to connect to data source."
//! What differs per type is only the set of values it admits, and each of those describes
//! itself by naming the value and what it is: `<VALUE> Authentication`. A connection type
//! that takes no credentials at all publishes no authentication configuration to describe.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: how many authentication types the
//! catalog records for the type (none, one, two, three) and which ones (an OAuth2
//! authorization server, an account's own user name and password, a vendor API token, the
//! caller's own identity), over types reached in different ways. The last test walks EVERY
//! type the service serves, so no entry is left with a descriptor of its own.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::CONNECTION_TYPE_CATALOG;

use crate::wire::{emulator, ok};

/// The sentence the service publishes as the description of the `AuthenticationType`
/// property, whichever connection type is asked about.
const AUTHENTICATION_TYPE_DESCRIPTION: &str = "Authentication type to connect to data source.";

/// One row: a connection type and the authentication types its catalog entry records, in the
/// order they are reported.
struct Row {
    connection_type: &'static str,
    authentication_types: &'static [&'static str],
}

/// One row per shape of credential set the catalog records.
const ROWS: &[Row] = &[
    // The vendor OAuth2 REST source, one authentication type.
    Row {
        connection_type: "ADOBEANALYTICS",
        authentication_types: &["OAUTH2"],
    },
    // A REST source whose vendor takes either an account's credentials or its own
    // authorization server, two of them.
    Row {
        connection_type: "SERVICENOW",
        authentication_types: &["BASIC", "OAUTH2"],
    },
    // A vendor API token, one of a different kind.
    Row {
        connection_type: "DATADOG",
        authentication_types: &["CUSTOM"],
    },
    // A record stream reached by a driver that takes any of three.
    Row {
        connection_type: "KAFKA",
        authentication_types: &["BASIC", "CUSTOM", "IAM"],
    },
    // An Amazon Web Services service, reached with the caller's own identity alone.
    Row {
        connection_type: "TIMESTREAM",
        authentication_types: &["IAM"],
    },
    // A VPC path, which reaches no data source and so takes no credentials at all.
    Row {
        connection_type: "NETWORK",
        authentication_types: &[],
    },
];

/// The `AuthenticationType` property of one description, or `None` where the description
/// carries no authentication configuration.
fn authentication_type(body: &Value) -> Option<&Value> {
    body.get("AuthenticationConfiguration")
        .and_then(|configuration| configuration.get("AuthenticationType"))
}

/// The allowed values of a property, as the pairs of value and description they carry.
fn allowed_values(property: &Value) -> Vec<(String, String)> {
    property["AllowedValues"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| {
                    (
                        value["Value"].as_str().unwrap_or_default().to_string(),
                        value["Description"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every row's descriptor is the published one, and admits exactly the types its entry
/// records, each describing itself.
#[tokio::test]
async fn the_authentication_type_descriptor_is_the_published_one() {
    let router = emulator();

    for row in ROWS {
        let case = row.connection_type;
        let body = ok(
            &router,
            "DescribeConnectionType",
            &json!({ "ConnectionType": case }),
        )
        .await;

        if row.authentication_types.is_empty() {
            assert!(
                authentication_type(&body).is_none(),
                "case {case}: a type that takes no credentials must describe no \
                 authentication, got {body}"
            );
            continue;
        }
        let property = authentication_type(&body)
            .unwrap_or_else(|| panic!("case {case}: expected an AuthenticationType, got {body}"));
        assert_eq!(
            property["Name"].as_str(),
            Some("AuthenticationType"),
            "case {case}: the property names itself, got {property}"
        );
        assert_eq!(
            property["Description"].as_str(),
            Some(AUTHENTICATION_TYPE_DESCRIPTION),
            "case {case}: expected the published description, got {property}"
        );
        assert_eq!(
            property["Required"].as_bool(),
            Some(true),
            "case {case}: the authentication type is required, got {property}"
        );
        let expected: Vec<(String, String)> = row
            .authentication_types
            .iter()
            .map(|kind| ((*kind).to_string(), format!("{kind} Authentication")))
            .collect();
        assert_eq!(
            allowed_values(property),
            expected,
            "case {case}: expected the admitted values {expected:?}, got {property}"
        );
    }
}

/// No entry of the catalog is left out: every connection type the service serves publishes
/// the same descriptor, with each value it admits describing itself the same way.
#[tokio::test]
async fn every_catalog_entry_publishes_that_same_descriptor() {
    let router = emulator();

    for entry in CONNECTION_TYPE_CATALOG {
        let case = entry.connection_type;
        let body = ok(
            &router,
            "DescribeConnectionType",
            &json!({ "ConnectionType": case }),
        )
        .await;
        let Some(property) = authentication_type(&body) else {
            assert!(
                entry.authentication_types.is_empty(),
                "case {case}: a type recording credentials must describe them, got {body}"
            );
            continue;
        };
        assert_eq!(
            property["Description"].as_str(),
            Some(AUTHENTICATION_TYPE_DESCRIPTION),
            "case {case}: expected the published description, got {property}"
        );
        for (value, description) in allowed_values(property) {
            assert_eq!(
                description,
                format!("{value} Authentication"),
                "case {case}: the value {value:?} must describe itself, got {property}"
            );
        }
    }
}
