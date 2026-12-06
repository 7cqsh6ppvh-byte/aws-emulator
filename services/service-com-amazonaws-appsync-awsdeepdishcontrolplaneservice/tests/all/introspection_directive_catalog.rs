// SPDX-License-Identifier: CC0-1.0

//! The DIRECTIVES an introspection document reports, end to end over HTTP: what
//! `GetIntrospectionSchema`'s `JSON` representation says under `$.data.__schema.directives`.
//!
//! The rules asserted here, each one level above the single call that exposed the defect:
//!
//! 1. the introspection result reports EVERY directive the schema supports — the ones its own
//!    document defines and the ones every schema of this service holds without defining them
//!    — each rendered as the whole `__Directive` the introspection system declares: its name,
//!    its description, the locations it may be applied at, the arguments it takes (each with
//!    its own name, description, type and default) and the legacy `onOperation`/`onFragment`/
//!    `onField` flags, and no other member;
//! 2. those legacy flags are the pre-`locations` form of the same question, so each is true
//!    exactly when the directive names a location that flag covers — an operation, a fragment
//!    or a field — whoever declared the directive;
//! 3. the member is part of the document whatever `includeDirectives` says, because the
//!    document is the RESULT of GraphQL's introspection query over the schema rather than a
//!    schema document: the flag chooses what the `SDL` representation prints
//!    (`introspection_schema_canonical_rendering`).
//!
//! Every case goes through the router the production emulator mounts, and the rows span what
//! the rules generalise over: the locations a definition names (one at a time, and
//! combinations), whether the directive is one the service holds or one the document defines,
//! whether it takes arguments, and what the call asks of `includeDirectives`.

use serde_json::Value;
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::schema_creation::{await_creation, start_creation};
use crate::source_api_association::{create_api, router, REGION};

/// One directive the introspection result must report, as the `__Directive` members it
/// carries.
#[derive(Debug)]
struct Reported {
    /// The directive's name, which is what the result is read by.
    name: &'static str,
    /// The description the directive carries, or `None` for one that carries none.
    description: Option<&'static str>,
    /// The locations it may be applied at, in the order the result reports them.
    locations: &'static [&'static str],
    /// Each argument it takes, as `(name, description, defaultValue)`.
    arguments: &'static [(&'static str, Option<&'static str>, Option<&'static str>)],
}

/// The directives EVERY schema of this service holds without defining them, with the text the
/// service reports each one under.
///
/// Source: the service's own catalog of them,
/// `service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state`'s introspection
/// system (`SCHEMA_DIRECTIVES_SDL`), which is recorded service text. Written out here rather
/// than read off that catalog, so a change of the text a client reads is caught rather than
/// followed.
const HELD_BY_EVERY_SCHEMA: &[Reported] = &[
    Reported {
        name: "include",
        description: Some(
            "Directs the executor to include this field or fragment only when the `if` \
             argument is true",
        ),
        locations: &["FIELD", "FRAGMENT_SPREAD", "INLINE_FRAGMENT"],
        arguments: &[("if", Some("Included when true."), None)],
    },
    Reported {
        name: "skip",
        description: Some(
            "Directs the executor to skip this field or fragment when the `if`'argument is \
             true.",
        ),
        locations: &["FIELD", "FRAGMENT_SPREAD", "INLINE_FRAGMENT"],
        arguments: &[("if", Some("Skipped when true."), None)],
    },
    Reported {
        name: "defer",
        description: Some("This directive allows results to be deferred during execution"),
        locations: &["FIELD"],
        arguments: &[],
    },
    Reported {
        name: "deprecated",
        description: None,
        locations: &["FIELD_DEFINITION", "ENUM_VALUE"],
        arguments: &[("reason", None, Some("\"No longer supported\""))],
    },
    Reported {
        name: "aws_api_key",
        description: Some(
            "Tells the service this field/object has access authorized by an API key.",
        ),
        locations: &["OBJECT", "FIELD_DEFINITION"],
        arguments: &[],
    },
    Reported {
        name: "aws_iam",
        description: Some(
            "Tells the service this field/object has access authorized by sigv4 signing.",
        ),
        locations: &["OBJECT", "FIELD_DEFINITION"],
        arguments: &[],
    },
    Reported {
        name: "aws_oidc",
        description: Some(
            "Tells the service this field/object has access authorized by an OIDC token.",
        ),
        locations: &["OBJECT", "FIELD_DEFINITION"],
        arguments: &[],
    },
    Reported {
        name: "aws_lambda",
        description: Some(
            "Tells the service this field/object has access authorized by a Lambda \
             Authorizer.",
        ),
        locations: &["OBJECT", "FIELD_DEFINITION"],
        arguments: &[],
    },
    Reported {
        name: "aws_cognito_user_pools",
        description: Some(
            "Tells the service this field/object has access authorized by a Cognito User \
             Pools token.",
        ),
        locations: &["OBJECT", "FIELD_DEFINITION"],
        arguments: &[(
            "cognito_groups",
            Some("List of cognito user pool groups which have access on this field"),
            None,
        )],
    },
    Reported {
        name: "aws_auth",
        description: Some("Directs the schema to enforce authorization on a field"),
        locations: &["FIELD_DEFINITION"],
        arguments: &[(
            "cognito_groups",
            Some("List of cognito user pool groups which have access on this field"),
            None,
        )],
    },
    Reported {
        name: "aws_subscribe",
        description: Some("Tells the service which mutation triggers this subscription."),
        locations: &["FIELD_DEFINITION"],
        arguments: &[(
            "mutations",
            Some("List of mutations which will trigger this subscription when they are called."),
            None,
        )],
    },
    Reported {
        name: "aws_publish",
        description: Some(
            "Tells the service which subscriptions will be published to when this mutation is \
             called. This directive is deprecated use @aws_susbscribe directive instead.",
        ),
        locations: &["FIELD_DEFINITION"],
        arguments: &[(
            "subscriptions",
            Some("List of subscriptions which will be published to when this mutation is called."),
            None,
        )],
    },
];

/// The members `__Directive` declares, which are the members an entry of the result carries
/// and the only ones.
///
/// Source: the introspection system this service reports
/// (`state`'s `__Directive`: name, description, locations, args and the legacy flags).
const DIRECTIVE_MEMBERS: &[&str] = &[
    "name",
    "description",
    "locations",
    "args",
    "onOperation",
    "onFragment",
    "onField",
];

/// One row of the legacy-flag table: a directive definition's locations, and the flags a
/// directive applicable there carries.
#[derive(Debug)]
struct Flags {
    /// The name the row's own definition declares, which the result is read by.
    name: &'static str,
    /// The locations its definition names, as the SDL writes them after `on`.
    locations: &'static str,
    /// `(onOperation, onFragment, onField)`, in that order.
    expected: (bool, bool, bool),
}

/// The rows the legacy-flag rule is asserted over: every location GraphQL names a directive
/// may be applied at, one at a time, and combinations that set several flags at once.
///
/// Source: `__DirectiveLocation` as this service's introspection system names it, plus
/// `SUBSCRIPTION`, which a schema may state though that enum does not name it.
const FLAG_ROWS: &[Flags] = &[
    Flags {
        name: "on_query",
        locations: "QUERY",
        expected: (true, false, false),
    },
    Flags {
        name: "on_mutation",
        locations: "MUTATION",
        expected: (true, false, false),
    },
    Flags {
        name: "on_subscription",
        locations: "SUBSCRIPTION",
        expected: (true, false, false),
    },
    Flags {
        name: "on_fragment_definition",
        locations: "FRAGMENT_DEFINITION",
        expected: (false, true, false),
    },
    Flags {
        name: "on_fragment_spread",
        locations: "FRAGMENT_SPREAD",
        expected: (false, true, false),
    },
    Flags {
        name: "on_inline_fragment",
        locations: "INLINE_FRAGMENT",
        expected: (false, true, false),
    },
    Flags {
        name: "on_selected_field",
        locations: "FIELD",
        expected: (false, false, true),
    },
    Flags {
        name: "on_field_definition",
        locations: "FIELD_DEFINITION",
        expected: (false, false, false),
    },
    Flags {
        name: "on_enum_value_and_object",
        locations: "ENUM_VALUE | OBJECT",
        expected: (false, false, false),
    },
    Flags {
        name: "on_schema_and_scalar",
        locations: "SCHEMA | SCALAR",
        expected: (false, false, false),
    },
    Flags {
        name: "on_a_field_and_its_definition",
        locations: "FIELD | FIELD_DEFINITION",
        expected: (false, false, true),
    },
    Flags {
        name: "everywhere_each_flag_covers",
        locations: "QUERY | FRAGMENT_SPREAD | FIELD",
        expected: (true, true, true),
    },
];

#[tokio::test]
async fn every_directive_the_schema_supports_is_reported_as_a_whole_directive() {
    let router = router();
    // A schema that defines a directive of its own: the result reports it beside the ones
    // every schema of the service holds, so both authors are covered by one read.
    let api_id = api_holding(
        &router,
        "directive-catalog",
        concat!(
            "\"The guard this API's own schema states.\"\n",
            "directive @guard(\n  \"Who may read it.\"\n  level: String! = \"owner\"\n) ",
            "on FIELD_DEFINITION\n\n",
            "type Query {\n  secret: String @guard\n}\n",
        ),
    )
    .await;

    let reported = directives_of(&router, &api_id, "format=JSON&includeDirectives=true").await;
    for held in HELD_BY_EVERY_SCHEMA {
        let entry = named(&reported, held.name);
        assert_eq!(
            entry["description"].as_str(),
            held.description,
            "case {:?}: expected the description {:?}, got {entry}",
            held.name,
            held.description
        );
        let locations: Vec<&str> = entry["locations"]
            .as_array()
            .map(|named| named.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            locations, held.locations,
            "case {:?}: expected the locations {:?}, got {locations:?}",
            held.name, held.locations
        );
        let arguments: Vec<(Option<&str>, Option<&str>, Option<&str>)> = entry["args"]
            .as_array()
            .map(|args| {
                args.iter()
                    .map(|argument| {
                        (
                            argument["name"].as_str(),
                            argument["description"].as_str(),
                            argument["defaultValue"].as_str(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let wanted: Vec<(Option<&str>, Option<&str>, Option<&str>)> = held
            .arguments
            .iter()
            .map(|(name, description, default)| (Some(*name), *description, *default))
            .collect();
        assert_eq!(
            arguments, wanted,
            "case {:?}: expected the arguments {wanted:?}, got {arguments:?}",
            held.name
        );
        // Every entry carries the members `__Directive` declares and no other, whatever
        // the directive is: a client reading one member of one entry reads it on all.
        let mut members: Vec<&str> = entry
            .as_object()
            .map(|entry| entry.keys().map(String::as_str).collect())
            .unwrap_or_default();
        members.sort_unstable();
        let mut declared: Vec<&str> = DIRECTIVE_MEMBERS.to_vec();
        declared.sort_unstable();
        assert_eq!(
            members, declared,
            "case {:?}: expected the members __Directive declares, got {members:?}",
            held.name
        );
    }

    // The directive the DOCUMENT defines is reported the same way, from its own definition.
    let own = named(&reported, "guard");
    assert_eq!(
        (
            own["description"].as_str(),
            own["locations"][0].as_str(),
            own["args"][0]["name"].as_str(),
            own["args"][0]["description"].as_str(),
            own["args"][0]["defaultValue"].as_str(),
        ),
        (
            Some("The guard this API's own schema states."),
            Some("FIELD_DEFINITION"),
            Some("level"),
            Some("Who may read it."),
            Some("\"owner\""),
        ),
        "case \"guard\": expected the definition the document writes, got {own}"
    );

    // An argument's TYPE is reported as a `__Type` reference, wrapper by wrapper: the
    // non-null `Boolean` GraphQL gives `@include`, and the list of `String` the service's
    // own link between a mutation and a subscription takes.
    let include = named(&reported, "include");
    assert_eq!(
        (
            include["args"][0]["type"]["kind"].as_str(),
            include["args"][0]["type"]["ofType"]["kind"].as_str(),
            include["args"][0]["type"]["ofType"]["name"].as_str(),
        ),
        (Some("NON_NULL"), Some("SCALAR"), Some("Boolean")),
        "case \"include\": expected a non-null Boolean argument, got {}",
        include["args"][0]["type"]
    );
    let subscribe = named(&reported, "aws_subscribe");
    assert_eq!(
        (
            subscribe["args"][0]["type"]["kind"].as_str(),
            subscribe["args"][0]["type"]["ofType"]["kind"].as_str(),
            subscribe["args"][0]["type"]["ofType"]["name"].as_str(),
        ),
        (Some("LIST"), Some("SCALAR"), Some("String")),
        "case \"aws_subscribe\": expected a list of String, got {}",
        subscribe["args"][0]["type"]
    );
}

#[tokio::test]
async fn the_legacy_flags_report_the_locations_a_directive_names() {
    let router = router();
    // One schema stating every row's definition, so the rule is read off one type system:
    // each row differs only in the locations its definition names.
    let mut document = String::new();
    for row in FLAG_ROWS {
        document.push_str(&format!(
            "directive @{} on {}\n\n",
            row.name, row.locations
        ));
    }
    document.push_str("type Query {\n  hello: String\n}\n");
    let api_id = api_holding(&router, "legacy-directive-flags", &document).await;

    let reported = directives_of(&router, &api_id, "format=JSON&includeDirectives=true").await;
    for row in FLAG_ROWS {
        let entry = named(&reported, row.name);
        let flags = (
            entry["onOperation"].as_bool(),
            entry["onFragment"].as_bool(),
            entry["onField"].as_bool(),
        );
        assert_eq!(
            flags,
            (
                Some(row.expected.0),
                Some(row.expected.1),
                Some(row.expected.2)
            ),
            "case {row:?}: expected the flags {:?}, got {entry}",
            row.expected
        );
    }

    // The flags a directive the SERVICE holds carries are read the same way: `@include`
    // applies to a field and to a fragment and to no operation, and a directive a schema
    // writes on its own definitions applies to none of the three.
    for (name, expected) in [
        ("include", (false, true, true)),
        ("skip", (false, true, true)),
        ("defer", (false, false, true)),
        ("deprecated", (false, false, false)),
        ("aws_api_key", (false, false, false)),
        ("aws_subscribe", (false, false, false)),
    ] {
        let entry = named(&reported, name);
        let flags = (
            entry["onOperation"].as_bool(),
            entry["onFragment"].as_bool(),
            entry["onField"].as_bool(),
        );
        assert_eq!(
            flags,
            (Some(expected.0), Some(expected.1), Some(expected.2)),
            "case {name:?}: expected the flags {expected:?}, got {entry}"
        );
    }
}

#[tokio::test]
async fn the_introspection_result_carries_the_directives_whatever_the_flag_says() {
    let router = router();
    let api_id = api_holding(
        &router,
        "directive-flag-on-the-result",
        "directive @guard on FIELD_DEFINITION\n\ntype Query {\n  secret: String\n}\n",
    )
    .await;

    // Every form the flag can take, the form that names it not at all included: the result
    // is the same document, because it is the result of the introspection query rather than
    // a schema document the flag prints.
    for query in [
        "format=JSON&includeDirectives=true",
        "format=JSON&includeDirectives=false",
        "format=JSON",
    ] {
        let reported = directives_of(&router, &api_id, query).await;
        let names: Vec<&str> = reported
            .iter()
            .filter_map(|directive| directive["name"].as_str())
            .collect();
        for supported in ["guard", "include", "skip", "deprecated", "aws_api_key"] {
            assert!(
                names.contains(&supported),
                "case {query:?}: expected the directive {supported:?} to be reported, got \
                 {names:?}"
            );
        }
        // One directive per name: a schema holds one definition of each.
        let mut unique: Vec<&str> = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            names.len(),
            "case {query:?}: expected each directive once, got {names:?}"
        );
    }
}

/// The entry of `reported` that names the directive `name`, or `Value::Null` where none does.
fn named(reported: &[Value], name: &str) -> Value {
    reported
        .iter()
        .find(|directive| directive["name"].as_str() == Some(name))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The directives the introspection result of `api_id` reports, read with `query` as the
/// request's query string.
async fn directives_of(
    router: &MultiServiceRouter,
    api_id: &str,
    query: &str,
) -> Vec<Value> {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!(
            "https://appsync.{REGION}.amazonaws.com/v1/apis/{api_id}/schema?{query}"
        ))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/{REGION}/appsync/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body().to_vec();
    assert_eq!(
        status,
        200,
        "case {query:?}: expected GetIntrospectionSchema 200, got {status} {:?}",
        String::from_utf8_lossy(&payload)
    );
    let document: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
    document["data"]["__schema"]["directives"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {query:?}: expected the introspection result to carry its directives, \
                 got {document}"
            )
        })
}

/// Create one GraphQL API, install `document` on it and wait for the creation the clock owes
/// to have been performed.
///
/// A wait on the CONDITION rather than on a fixed time (`crate::schema_creation`), so nothing
/// here depends on how fast the host runs.
async fn api_holding(router: &MultiServiceRouter, case: &str, document: &str) -> String {
    let api = create_api(router, case, state::GRAPHQL_API_TYPE).await;
    let started = start_creation(router, &api.id, document.as_bytes()).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: expected StartSchemaCreation 200, got {} {:?}",
        started.status, started.body
    );
    await_creation(router, &api.id, case).await;
    api.id
}
