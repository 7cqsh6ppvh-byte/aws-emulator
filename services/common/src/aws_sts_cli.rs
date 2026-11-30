// SPDX-License-Identifier: CC0-1.0

//! The AWS CLI's `aws sts get-caller-identity`, as a program a caller-supplied command line can
//! ask for: what one command line asks of the CLI, and the call that reports which identity the
//! line is running as.
//!
//! # The rule this module implements
//!
//! Several emulated services run a command line a client supplied — a container's `command`, a
//! cluster step's arguments, a build's commands — and such a line reaches a service of the
//! account through the AWS CLI, which "provides direct access to the public APIs of Amazon Web
//! Services" one command at a time. `aws sts get-caller-identity` "returns details about the IAM
//! user or role whose credentials are used to call the operation" (`GetCallerIdentity`), so a
//! command line asking it is answered the identity the session running that line SIGNS with —
//! the whole reason a workload is given a role of its own, and the one call that makes which
//! role it got observable from inside. The status the command exits with is the status of that
//! call, and the document it prints is the service's own answer: the user id, the account and the
//! ARN of the calling entity, in the format the line asked for.
//!
//! "No permissions are required to perform this operation", so there is no action for a
//! workload's role to be missing here: what decides the answer is WHICH credential the session
//! signs with, and a session holding none at all makes no call — which the CLI reports as its own
//! failure rather than as a service's refusal.
//!
//! That is ONE rule, so it lives here once rather than per service, beside the sibling command
//! groups ([`crate::aws_s3_cli`], [`crate::aws_sns_cli`], [`crate::aws_cloudwatch_cli`],
//! [`crate::aws_xray_cli`], [`crate::aws_ssm_cli`]). What each service keeps is its own — the
//! SESSION the line runs in and WHICH credential the call is signed with.
//!
//! Nothing here builds a client, resolves a name, opens a socket or starts a process. The client
//! these functions are HANDED is the one this workspace constructs for that hop
//! ([`crate::sts_client`]), whose HTTP client IS the emulator's own in-process callback
//! (`smithy_server_runtime::EmbeddedEmulator::http_client`): a `send()` on it is dispatched inside
//! this process to the emulated token service and reaches nothing off it — the SDK's own HTTPS
//! stack is not even compiled in (`aws-sdk-sts` is declared `default-features = false`), and the
//! endpoint URL that client carries is addressing for that transport rather than a host, built
//! from the Region alone. So the Region a command line names selects an endpoint of THIS emulator
//! and can never be an address, and the identity a command line is answered is the one this
//! emulator's own token service resolves for the presented credential.

use crate::aws_cli_options::{
    requested_printing, switches_of, CommandLine, OutputFormat, ResponseQuery, GLOBAL_PARAMETERS,
};

/// The CLI's command GROUP this program answers for: `aws sts`, the commands of the AWS Security
/// Token Service.
pub const STS_COMMAND_GROUP: &str = "sts";

/// The command of that group this program performs, as the CLI spells it: `get-caller-identity`.
/// SOURCE: the `aws sts` command reference. Every other command of the group — and every other
/// group — is one this program performs nothing of.
pub const PERFORMED_STS_COMMANDS: [&str; 1] = [GET_CALLER_IDENTITY_COMMAND];

/// `get-caller-identity`, the one command of [`PERFORMED_STS_COMMANDS`].
const GET_CALLER_IDENTITY_COMMAND: &str = "get-caller-identity";

/// The API operation that command calls, as the CLI names it in its account of a refusal.
pub const GET_CALLER_IDENTITY_OPERATION: &str = "GetCallerIdentity";

/// What ONE `aws sts get-caller-identity` command line asks for.
///
/// The operation models no input members of its own ("`GetCallerIdentity` models no input
/// members": the answer comes entirely from the credential the request was signed with), so what
/// one line carries is the options every command of every group takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetCallerIdentityCall {
    /// `--region`, and `None` for a line naming none.
    pub region: Option<String>,
    /// `--output`, the format the answer is printed in.
    pub output: OutputFormat,
    /// `--query`, the selection of the answer that is printed, and `None` for a line naming none
    /// — whose answer is printed whole.
    pub query: Option<ResponseQuery>,
}

/// What the command line `arguments` — the words AFTER the program name — asks of the CLI's
/// token-service commands, or `None` for every invocation this program performs nothing of.
///
/// It performs [`GET_CALLER_IDENTITY_COMMAND`] over the options every command takes. Every other
/// command of the group, and every parameter outside those options, is answered nothing for: a
/// line this program cannot read is one the caller's session reports as a command it could not
/// run rather than as a call of this emulator's choosing.
#[must_use]
pub fn requested_get_caller_identity(arguments: &[String]) -> Option<GetCallerIdentityCall> {
    let mut words = arguments.iter().map(String::as_str);
    if words.next()? != STS_COMMAND_GROUP {
        return None;
    }
    if !PERFORMED_STS_COMMANDS.contains(&words.next()?) {
        return None;
    }
    let line = CommandLine::read(words, &switches_of(&[]), &[])?;
    if !line.names_only(&GLOBAL_PARAMETERS) {
        return None;
    }
    let (output, query) = requested_printing(&line)?;
    Some(GetCallerIdentityCall {
        region: line.region(),
        output,
        query,
    })
}

/// Report the identity `client` signs as, and answer what the CLI prints for the call: the
/// response document, in the format the line asked for.
///
/// `client` is the in-process hop described in [the module docs](self): its transport is the
/// emulator's own callback, so the `send()` below dispatches to the emulated token service inside
/// this process and reaches nothing off it. WHICH identity is reported is therefore whichever
/// principal that client was built to sign as.
///
/// The Region the line named ([`GetCallerIdentityCall::region`]) is the CALLER's to apply: it
/// addresses the client it hands over — which is to say which emulated endpoint of this process
/// that client is built for — exactly as the sibling groups' calls do.
///
/// `Err` carries what the CLI reports about a call the service refused — its own error code and
/// message, in the CLI's words for one ([`crate::aws_cli_options::service_answered`]).
pub async fn read_caller_identity(
    client: &::aws_sdk_sts::Client,
    call: &GetCallerIdentityCall,
) -> Result<String, String> {
    let reported = client
        .get_caller_identity()
        .send()
        .await
        .map_err(|error| {
            crate::aws_cli_options::service_answered(GET_CALLER_IDENTITY_OPERATION, &error)
        })?;
    // The three members the operation answers (`GetCallerIdentityResponse`), carrying what the
    // service answered and no others — a member it answered nothing for is absent, never filled
    // in.
    let mut document = ::serde_json::Map::new();
    for (member, value) in [
        ("UserId", reported.user_id()),
        ("Account", reported.account()),
        ("Arn", reported.arn()),
    ] {
        if let Some(value) = value {
            document.insert(
                member.to_string(),
                ::serde_json::Value::String(value.to_string()),
            );
        }
    }
    crate::aws_cli_options::printed_selection(
        &::serde_json::Value::Object(document),
        call.output,
        call.query.as_ref(),
    )
}

#[cfg(test)]
mod tests {
    use super::{requested_get_caller_identity, GetCallerIdentityCall};
    use crate::aws_cli_options::{OutputFormat, ResponseQuery};

    /// The words of a command line after the program name, as a session hands them to a program.
    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(ToString::to_string).collect()
    }

    /// One call with no option named at all, which is the shortest invocation this program
    /// performs.
    fn call() -> GetCallerIdentityCall {
        GetCallerIdentityCall {
            region: None,
            output: OutputFormat::Json,
            query: None,
        }
    }

    /// RULE: `aws sts get-caller-identity` over the options every command takes is what this
    /// program performs of the token-service group, and every other invocation is one it answers
    /// nothing for — so the session reports it as a command it could not run rather than as a
    /// call.
    ///
    /// The rows differ along what the rule generalises over: whether the line names the command at
    /// all, the options that decide where the call goes and how its answer is printed, both
    /// spellings of an option's value, and the forms that are no invocation of this command.
    #[test]
    fn the_invocations_this_program_performs() {
        // (case, the arguments after `aws`, what it asks for)
        let rows: [(&str, &str, Option<GetCallerIdentityCall>); 12] = [
            (
                "the command on its own, which is how an image whose entry point is the CLI is \
                 given it",
                "sts get-caller-identity",
                Some(call()),
            ),
            (
                "the answer asked for as tab-separated values",
                "sts get-caller-identity --output text",
                Some(GetCallerIdentityCall {
                    output: OutputFormat::Text,
                    ..call()
                }),
            ),
            (
                "the format named with an equals sign",
                "sts get-caller-identity --output=json",
                Some(call()),
            ),
            (
                "a Region named for the call",
                "sts get-caller-identity --region eu-west-1",
                Some(GetCallerIdentityCall {
                    region: Some("eu-west-1".to_string()),
                    ..call()
                }),
            ),
            (
                "both options at once",
                "sts get-caller-identity --region us-east-2 --output text",
                Some(GetCallerIdentityCall {
                    region: Some("us-east-2".to_string()),
                    output: OutputFormat::Text,
                    ..call()
                }),
            ),
            (
                "an output format the CLI prints and this program does not",
                "sts get-caller-identity --output yaml",
                None,
            ),
            (
                // `--query` SELECTS part of the answer: the expression is evaluated over the
                // response document, so the line is an invocation whose answer is that selection.
                "a line asking for one member of the answer to be selected",
                "sts get-caller-identity --query Arn --output text",
                Some(GetCallerIdentityCall {
                    output: OutputFormat::Text,
                    query: ResponseQuery::read("Arn"),
                    ..call()
                }),
            ),
            (
                "a line whose selection the query language does not accept",
                "sts get-caller-identity --query 'Arn",
                None,
            ),
            (
                "another command of the same group",
                "sts assume-role --role-arn arn:aws:iam::000000000000:role/other \
                 --role-session-name probe",
                None,
            ),
            (
                "a parameter this command does not take",
                "sts get-caller-identity --role-arn arn:aws:iam::000000000000:role/other",
                None,
            ),
            (
                "an operand, which this command does not take",
                "sts get-caller-identity now",
                None,
            ),
            (
                "the command of another group spelled the same way",
                "iam get-caller-identity",
                None,
            ),
        ];
        for (case, line, expected) in rows {
            let asked = requested_get_caller_identity(&words(line));
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
    }

    /// RULE: a line carrying no words at all, or naming the group alone, is no invocation either —
    /// the reading never reaches past the words it was given.
    #[test]
    fn a_line_naming_no_command_is_no_invocation() {
        for case in [vec![], vec!["sts".to_string()]] {
            let asked = requested_get_caller_identity(&case);
            assert!(
                asked.is_none(),
                "case {case:?}: expected no call to be read, got {asked:?}"
            );
        }
    }
}
