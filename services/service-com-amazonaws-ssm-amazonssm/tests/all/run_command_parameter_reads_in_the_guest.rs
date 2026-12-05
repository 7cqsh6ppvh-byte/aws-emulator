// SPDX-License-Identifier: CC0-1.0

//! The PARAMETERS a managed node's guest reads for itself: `aws ssm get-parameter` and its batch
//! form run through Run Command, with Systems Manager, Amazon EC2, IAM and AWS STS on one engine
//! ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test: a managed node's guest provides the AWS CLI its image ships, and a command
//! line of a group that CLI's reading performs is carried out against this emulator's own
//! service, signed as the session of the role the instance profile carries — so a script's
//! `aws ssm get-parameter`/`get-parameters` is answered by this very service's own parameter
//! store, printed in the form the line asked for, and the invocation reports `Success` with
//! response code 0 and nothing on standard error. A call the service REFUSES is reported as that
//! refusal, in the CLI's words for one, with the status the CLI gives a service error — never as
//! a program the guest does not have.
//!
//! Why a client cares: the standard way to configure a fleet without rebuilding its machines is
//! to put the setting in Parameter Store and have the node read it; a guest whose CLI answers
//! `command not found` for that line leaves every such bootstrap script dead, and a client cannot
//! tell an absent program from a denied read.
//!
//! The rows differ along what the rule generalises over: which command of the group the line
//! names (the single read and the batch read), the printing it asks for (the whole document, one
//! member selected, several values selected), the TYPE of the parameter read (a `String` and a
//! `StringList`), and a read the service refuses (a name no parameter of the account has). That
//! the call is really made BY the node's role — so the policies in force on that role decide it —
//! is its own case, over a node whose role carries no statement for the read.

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN, REGION};
use super::guest_instance_profile_identity::{online, profile_carrying_role, settled_invocation};

/// The status the CLI exits with when the service refused its request: "254 -- The command was
/// successfully parsed and a request was made to the specified service but the service returned
/// an error" (AWS CLI return codes).
const SERVICE_ERROR_STATUS: i64 = 254;

/// The statement a role needs to read a parameter: `AmazonSSMManagedInstanceCore` carries no
/// `ssm:GetParameter`, so a client whose nodes read their settings out of Parameter Store grants
/// it beside that policy — which is what this suite's node runs as.
const PARAMETER_READ_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["ssm:GetParameter","ssm:GetParameters"],"Resource":"*"}]}"#;

/// What one row expects of the invocation its line produced.
struct Expected {
    /// What the CLI must have printed on standard output, trimmed.
    output: &'static str,
    /// The response code the invocation must report.
    response_code: i64,
    /// What standard error must carry, as a fragment of the sentence the CLI words a service's
    /// refusal in — empty for a line whose call was carried out.
    errors: &'static str,
}

/// RULE: the guest's CLI reads the account's own parameters, as the role the node runs as, and
/// prints them in the form the line asked for.
#[tokio::test]
async fn a_guest_reads_the_accounts_parameters_through_its_own_cli() {
    let case = "a node whose profile carries a role its agent registers with";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile =
        profile_carrying_role(&emulator, case, "guest-parameter-profile", "guest-parameter-role")
            .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", "guest-parameter-role"),
                ("PolicyName", "read-fleet-parameters"),
                ("PolicyDocument", PARAMETER_READ_POLICY),
            ],
        )
        .await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;

    // The settings a client puts in the store before the node reads them, each written through
    // this service's own front door: one plain value and one list, the two unencrypted types a
    // parameter can have.
    for (name, kind, value) in [
        ("/fleet/mode", "String", "maintenance"),
        ("/fleet/hosts", "StringList", "alpha,beta"),
    ] {
        let (status, answered) = emulator
            .ssm(
                REGION,
                "PutParameter",
                &json!({"Name": name, "Type": kind, "Value": value}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutParameter {name} must be served, got {status}: {answered}"
        );
    }

    // (case, the command line the script runs, what the invocation must report)
    let rows: [(&str, &str, Expected); 5] = [
        (
            "one value selected, which is how a script takes a setting into a variable",
            "aws ssm get-parameter --name /fleet/mode --query Parameter.Value --output text",
            Expected {
                output: "maintenance",
                response_code: 0,
                errors: "",
            },
        ),
        (
            "a list-typed parameter, read the same way",
            "aws ssm get-parameter --name /fleet/hosts --query Parameter.Value --output text",
            Expected {
                output: "alpha,beta",
                response_code: 0,
                errors: "",
            },
        ),
        (
            "the parameter's own type selected, which is how a script branches on it",
            "aws ssm get-parameter --name /fleet/hosts --query Parameter.Type --output text",
            Expected {
                output: "StringList",
                response_code: 0,
                errors: "",
            },
        ),
        (
            "the batch read, which is how a script takes several settings in one call",
            "aws ssm get-parameters --names /fleet/mode /fleet/hosts \
             --query Parameters[].Value --output text",
            Expected {
                output: "maintenance\nalpha,beta",
                response_code: 0,
                errors: "",
            },
        ),
        (
            "a name no parameter of the account has, which the service refuses",
            "aws ssm get-parameter --name /fleet/absent --query Parameter.Value --output text",
            Expected {
                output: "",
                response_code: SERVICE_ERROR_STATUS,
                errors: "(ParameterNotFound) when calling the GetParameter operation",
            },
        ),
    ];
    for (row, command, expected) in rows {
        let invocation: Value =
            settled_invocation(&emulator, row, &instance, &[command.to_string()]).await;
        assert_eq!(
            invocation["ResponseCode"].as_i64(),
            Some(expected.response_code),
            "case {row:?}: {command:?} must exit {}, got {invocation}",
            expected.response_code
        );
        let written = invocation["StandardOutputContent"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        // Compared as the LINES the CLI wrote, in no particular order: a batch read's answer
        // carries one value per parameter and the order they come back in is the service's own,
        // so what a row states is which values were printed.
        let mut printed: Vec<&str> = written.lines().collect();
        printed.sort_unstable();
        let mut wanted: Vec<&str> = expected.output.lines().collect();
        wanted.sort_unstable();
        assert_eq!(
            printed, wanted,
            "case {row:?}: {command:?} must print {:?}, got {written:?}",
            expected.output
        );
        let errors = invocation["StandardErrorContent"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if expected.errors.is_empty() {
            assert_eq!(
                errors, "",
                "case {row:?}: expected nothing on standard error, got {invocation}"
            );
        } else {
            assert!(
                errors.contains(expected.errors),
                "case {row:?}: expected the service's own refusal carrying {:?}, got {errors:?}",
                expected.errors
            );
        }
    }
}

/// RULE's other half: the read is really made BY the session of the node's own role, so a node
/// whose role carries no statement for it is REFUSED by the service — in the CLI's own words for
/// a refusal, with the status it gives a service error — rather than answered a value.
#[tokio::test]
async fn a_node_whose_role_may_not_read_a_parameter_is_refused() {
    let case = "a node running as the core managed-node policy alone, which carries no parameter read";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile =
        profile_carrying_role(&emulator, case, "guest-coreonly-profile", "guest-coreonly-role")
            .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;
    let (status, answered) = emulator
        .ssm(
            REGION,
            "PutParameter",
            &json!({"Name": "/fleet/sealed", "Type": "String", "Value": "unreadable"}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutParameter must be served, got {status}: {answered}"
    );

    let invocation: Value = settled_invocation(
        &emulator,
        case,
        &instance,
        &["aws ssm get-parameter --name /fleet/sealed --query Parameter.Value --output text"
            .to_string()],
    )
    .await;
    assert_eq!(
        invocation["ResponseCode"].as_i64(),
        Some(SERVICE_ERROR_STATUS),
        "case {case:?}: a refused call must exit {SERVICE_ERROR_STATUS}, got {invocation}"
    );
    let errors = invocation["StandardErrorContent"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        errors.contains("(AccessDeniedException) when calling the GetParameter operation")
            && errors.contains(&format!("assumed-role/guest-coreonly-role/{instance}")),
        "case {case:?}: expected the service's refusal of the node's own session, got {errors:?}"
    );
    assert_eq!(
        invocation["StandardOutputContent"].as_str(),
        Some(""),
        "case {case:?}: a refused call prints no value, got {invocation}"
    );
}
