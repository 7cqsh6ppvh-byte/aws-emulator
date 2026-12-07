// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the WORDS a refusal of an instance profile this account does not
//! hold is stated in, read beside the sentence a value a constraint does not admit earns.
//!
//! The emulator, the signed wire calls and the IAM staging are the ones
//! `tests/all/parameter_value_refusal_wording.rs` drives — imported from it, so there is one
//! copy of the wire path and an instance profile a client created with
//! `CreateInstanceProfile` is the profile Image Builder resolves.
//!
//! The rule under test: a well-formed `instanceProfileName` the account holds no IAM instance
//! profile under is refused HTTP 400 `InvalidParameterValueException`
//! (`smithy_query(query="shape",shape="InvalidParameterValueException")`: a client error,
//! `@httpError` 400) stating `Invalid parameter value for <member>: ` followed by the
//! requirement that value had to satisfy, with `<member>` the input member the value arrived
//! in and the submitted name withheld — whichever operation carried the member. A value a
//! MODELLED constraint, a document the request carried or an opaque token does not admit is a
//! different class and keeps this service's parameter-value sentence (`The value supplied for
//! parameter '<member>' is not valid. <requirement>`), so one refusal class is not re-worded
//! into the other.
//!
//! The rows span what the rule generalises over: which operation carried the value (the
//! create that mints a configuration and the update that replaces one), the form of the name
//! (a plain name, the same name in another case, a name of the punctuation the member's
//! `@pattern` admits, a name at IAM's own length maximum), and which class established the
//! refusal (an IAM lookup, the member's own `@pattern`, a reading of a workflow document, a
//! page token this service never issued). The accepted control is in the same table, so the
//! refusal is not what every row would answer.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::parameter_value_refusal_wording::{
    call, configuration_arn, emulator, shape_name, stage_iam, ABSENT_PROFILE, HELD_PROFILE,
    INVALID_PARAMETER_VALUE, UNREADABLE_WORKFLOW_DOCUMENT,
};

/// The requirement an unresolvable instance profile earns: the sentence that follows the
/// prefix.
const ABSENT_PROFILE_REQUIREMENT: &str = "The provided instance profile does not exist. Please \
                                          specify a different instance profile and try again.";

/// The member an instance profile name arrives in, as the API addresses it — the input member
/// both `CreateInfrastructureConfiguration` and `UpdateInfrastructureConfiguration` declare
/// (`smithy_query(query="operation",operation="CreateInfrastructureConfiguration,\
/// UpdateInfrastructureConfiguration")`).
const MEMBER: &str = "instanceProfileName";

/// The expression `InstanceProfileNameType` admits, as the model writes it
/// (`smithy_query(query="shape",shape="InstanceProfileNameType")`: `@length` 1..256,
/// `@pattern ^[\w+=,.@-]+$`).
const NAME_PATTERN: &str = r"^[\w+=,.@-]+$";

/// The configuration every update row replaces, created with the profile this account holds.
const UPDATED_CONFIGURATION: &str = "prefix-probe-config";

/// What a row expects of the answer.
enum Expected {
    /// Refused as a profile this account holds none of: the prefix form, naming `member`.
    AbsentProfile { member: &'static str },
    /// Refused as a value a constraint does not admit: this service's parameter-value
    /// sentence, naming `member` and stating `requirement`.
    Constraint {
        member: &'static str,
        requirement: String,
    },
    /// Accepted: the value is one the service admits and the profile one the account holds.
    Accepted,
}

impl Expected {
    /// The whole message the answer must carry, or `None` when the row is accepted.
    fn message(&self) -> Option<String> {
        match self {
            Self::AbsentProfile { member } => {
                Some(format!("Invalid parameter value for {member}: {ABSENT_PROFILE_REQUIREMENT}"))
            }
            Self::Constraint {
                member,
                requirement,
            } => Some(format!(
                "The value supplied for parameter '{member}' is not valid. {requirement}"
            )),
            Self::Accepted => None,
        }
    }
}

/// One row: a request, the value it carried, and what the answer must be.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: &'static str,
    body: Value,
    /// The value the row is about, which no refusal may echo. Empty when the row carries
    /// none (a page token is the value itself).
    submitted: String,
    /// The configuration name a create row mints, read back to show a refusal stored
    /// nothing.
    created: Option<String>,
    expected: Expected,
}

/// A name of `length` characters that nothing ever created, built from the word characters
/// the member's `@pattern ^[\w+=,.@-]+$` admits. 128 is IAM's own maximum for an instance
/// profile name (`iam#instanceProfileNameType`, `@length` 1..128), so a name that long is one
/// IAM still answers about.
fn absent_name_of_length(length: usize) -> String {
    "ImageBuilderProfileNothingHolds"
        .chars()
        .cycle()
        .take(length)
        .collect()
}

/// The create row naming `profile`, minting the configuration `name`.
fn create_row(
    case: &'static str,
    index: usize,
    name: &str,
    profile: String,
    expected: Expected,
) -> Row {
    Row {
        case,
        method: "PUT",
        uri: "/CreateInfrastructureConfiguration",
        body: json!({
            "name": name,
            "instanceProfileName": profile,
            "clientToken": format!("iptok-{index}"),
        }),
        submitted: profile,
        created: Some(name.to_string()),
        expected,
    }
}

/// The update row naming `profile` on the configuration the setup created.
fn update_row(case: &'static str, index: usize, profile: String, expected: Expected) -> Row {
    Row {
        case,
        method: "PUT",
        uri: "/UpdateInfrastructureConfiguration",
        body: json!({
            "infrastructureConfigurationArn": configuration_arn(UPDATED_CONFIGURATION),
            "instanceProfileName": profile,
            "clientToken": format!("uptok-{index}"),
        }),
        submitted: profile,
        created: None,
        expected,
    }
}

/// The requirement a value the member's own `@pattern` does not admit earns.
fn pattern_requirement() -> String {
    format!("{MEMBER} must match pattern {NAME_PATTERN}")
}

/// The rows: every form of a name this account holds no profile under, in each operation that
/// carries the member, beside the other refusal classes and the accepted control.
fn rows() -> Vec<Row> {
    let absent_forms: Vec<(&'static str, String)> = vec![
        ("a name nothing ever created", ABSENT_PROFILE.to_string()),
        (
            "that name in another case, which IAM does not distinguish either",
            ABSENT_PROFILE.to_lowercase(),
        ),
        (
            "a name made of the punctuation the member's pattern admits",
            "profile+=,.@-name".to_string(),
        ),
        (
            "a name at IAM's own length maximum",
            absent_name_of_length(128),
        ),
    ];

    let mut rows = Vec::new();
    for (index, (case, profile)) in absent_forms.into_iter().enumerate() {
        rows.push(create_row(
            case,
            index,
            &format!("prefix-probe-row-{index}"),
            profile.clone(),
            Expected::AbsentProfile { member: MEMBER },
        ));
        rows.push(update_row(
            case,
            index,
            profile,
            Expected::AbsentProfile { member: MEMBER },
        ));
    }

    // The SAME member, refused for its modelled `@pattern` instead of by the lookup: the
    // class keeps this service's parameter-value sentence.
    rows.push(create_row(
        "a profile name the member's own pattern does not admit",
        90,
        "prefix-probe-row-90",
        "not a profile name".to_string(),
        Expected::Constraint {
            member: MEMBER,
            requirement: pattern_requirement(),
        },
    ));
    rows.push(update_row(
        "a profile name the member's own pattern does not admit, on an update",
        91,
        "not a profile name".to_string(),
        Expected::Constraint {
            member: MEMBER,
            requirement: pattern_requirement(),
        },
    ));

    // Another member and another class, so the sentence is not re-worded service-wide: a
    // reading of a document the request carried, and a page token this service never issued.
    rows.push(Row {
        case: "a workflow document whose step breaks what its fields admit",
        method: "PUT",
        uri: "/CreateWorkflow",
        body: json!({
            "name": "prefix-probe-workflow",
            "semanticVersion": "1.0.0",
            "type": "BUILD",
            "clientToken": "iptok-92",
            "data": UNREADABLE_WORKFLOW_DOCUMENT,
        }),
        submitted: String::new(),
        created: None,
        expected: Expected::Constraint {
            member: "data",
            requirement: String::from(
                "YAML parse error: data.steps[0].onFailure must be one of ['Abort', 'Continue']",
            ),
        },
    });
    rows.push(Row {
        case: "a page token this service did not issue",
        method: "POST",
        uri: "/ListInfrastructureConfigurations",
        body: json!({ "nextToken": "not-a-token-this-service-issued" }),
        submitted: String::new(),
        created: None,
        expected: Expected::Constraint {
            member: "nextToken",
            requirement: String::from("The provided token does not meet the required format."),
        },
    });

    // The control: the profile this account DOES hold is accepted, so the refusal above is
    // not what every row answers.
    rows.push(create_row(
        "the instance profile this account does hold",
        99,
        "prefix-probe-row-99",
        HELD_PROFILE.to_string(),
        Expected::Accepted,
    ));
    rows
}

/// `GetInfrastructureConfiguration` for the configuration named `name`.
async fn read(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    let arn = configuration_arn(name);
    let (status, body, _) = call(
        router,
        "GET",
        &format!("/GetInfrastructureConfiguration?infrastructureConfigurationArn={arn}"),
        None,
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn an_absent_instance_profile_and_an_inadmissible_value_are_refused_in_their_own_words() {
    let router = emulator();
    stage_iam(&router).await;

    // The configuration every update row replaces: created with the profile this account DOES
    // hold, so each refusal below is about the value that request carried.
    let (status, created, _) = call(
        &router,
        "PUT",
        "/CreateInfrastructureConfiguration",
        Some(&json!({
            "name": UPDATED_CONFIGURATION,
            "instanceProfileName": HELD_PROFILE,
            "clientToken": "iptok-setup",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the create must succeed, got {status} with {created}"
    );

    for row in rows() {
        let (status, answered, error_type) =
            call(&router, row.method, row.uri, Some(&row.body)).await;

        let Some(expected) = row.expected.message() else {
            assert_eq!(
                status, 200,
                "case {:?}: a value this service admits must be accepted, got {status} with \
                 {answered}",
                row.case
            );
            continue;
        };

        assert_eq!(
            status, 400,
            "case {:?} on {}: expected HTTP 400, got {status} with {answered}",
            row.case, row.uri
        );
        let code = answered
            .get("__type")
            .and_then(Value::as_str)
            .map(shape_name)
            .unwrap_or_default();
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {:?} on {}: expected $.__type {INVALID_PARAMETER_VALUE:?}, got {code:?}",
            row.case, row.uri
        );
        assert_eq!(
            error_type, INVALID_PARAMETER_VALUE,
            "case {:?} on {}: expected x-amzn-errortype {INVALID_PARAMETER_VALUE:?}, got \
             {error_type:?}",
            row.case, row.uri
        );
        let message = answered
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {:?} on {}: expected the message {expected:?}, got {message:?}",
            row.case, row.uri
        );
        // The value the caller submitted is WITHHELD: the requirement is what the value had
        // to satisfy, not the one value that missed it.
        if !row.submitted.is_empty() {
            assert!(
                !message.contains(row.submitted.as_str()),
                "case {:?} on {}: expected the submitted value {:?} to be withheld, got \
                 {message:?}",
                row.case,
                row.uri,
                row.submitted
            );
        }

        // A refused create stored nothing, and a refused update left the stored
        // configuration reporting the profile it was created with.
        match row.created.as_deref() {
            Some(name) => {
                let (status, missing) = read(&router, name).await;
                assert_eq!(
                    status, 404,
                    "case {:?} on {}: a refused create must store nothing, got {status} with \
                     {missing}",
                    row.case, row.uri
                );
            }
            None => {
                let (status, read_back) = read(&router, UPDATED_CONFIGURATION).await;
                assert_eq!(
                    status, 200,
                    "case {:?} on {}: the configuration must read back, got {status} with \
                     {read_back}",
                    row.case, row.uri
                );
                let reported = read_back["infrastructureConfiguration"]["instanceProfileName"]
                    .as_str()
                    .unwrap_or_default();
                assert_eq!(
                    reported, HELD_PROFILE,
                    "case {:?} on {}: expected the stored profile {HELD_PROFILE:?}, got \
                     {reported:?}",
                    row.case, row.uri
                );
            }
        }
    }
}

#[tokio::test]
async fn a_client_recovers_the_refused_member_from_the_absent_profile_refusal() {
    let router = emulator();
    stage_iam(&router).await;

    // The reading a client does of this refusal class: the member sits between the fixed
    // prefix and the colon that introduces the requirement.
    const OPENING: &str = "Invalid parameter value for ";
    const SEPARATOR: &str = ": ";

    for (index, profile) in [
        ABSENT_PROFILE.to_string(),
        "profile+=,.@-name".to_string(),
        absent_name_of_length(128),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, refused, _) = call(
            &router,
            "PUT",
            "/CreateInfrastructureConfiguration",
            Some(&json!({
                "name": format!("prefix-reading-row-{index}"),
                "instanceProfileName": profile,
                "clientToken": format!("rtok-{index}"),
            })),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {profile:?}: expected HTTP 400, got {status} with {refused}"
        );
        let message = refused
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let named = message
            .strip_prefix(OPENING)
            .and_then(|rest| rest.split_once(SEPARATOR))
            .map(|(member, _)| member);
        assert_eq!(
            named,
            Some(MEMBER),
            "case {profile:?}: expected the refusal to name the member {MEMBER:?} after the \
             fixed prefix, got {named:?} from {message:?}"
        );
        let requirement = message
            .strip_prefix(OPENING)
            .and_then(|rest| rest.split_once(SEPARATOR))
            .map(|(_, requirement)| requirement)
            .unwrap_or_default();
        assert_eq!(
            requirement, ABSENT_PROFILE_REQUIREMENT,
            "case {profile:?}: expected the requirement {ABSENT_PROFILE_REQUIREMENT:?}, got \
             {requirement:?}"
        );
    }
}
