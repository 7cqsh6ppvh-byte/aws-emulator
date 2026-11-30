// SPDX-License-Identifier: CC0-1.0

//! The AWS CLI's parameter READS — `aws ssm get-parameter` and `aws ssm get-parameters` — as
//! programs a caller-supplied command line can ask for: what one command line asks of the CLI, and
//! the call that reads the parameters it names.
//!
//! # The rule this module implements
//!
//! Several emulated services run a command line a client supplied — a container's `command`, a
//! cluster step's arguments, a build's commands — and such a line reaches a service of the
//! account through the AWS CLI, which "provides direct access to the public APIs of Amazon Web
//! Services" one command at a time. `aws ssm get-parameter` "gets information about a single
//! parameter" (`GetParameter`) and `aws ssm get-parameters` "gets information about one or more
//! parameters" (`GetParameters`), so a command line that reads its configuration is answered the
//! values those parameters hold in the account — which is how a workload takes its settings from
//! the parameter store, and how a change a client puts there reaches the next read. The status the
//! command exits with is the status of that call, and WHO made it is whichever principal the
//! session running the line signs with: a workload whose role does not carry the action is
//! refused, and the command reports that refusal verbatim as the CLI words a service's own.
//!
//! That is ONE rule, so it lives here once rather than per service, beside the sibling command
//! groups ([`crate::aws_s3_cli`], [`crate::aws_sns_cli`], [`crate::aws_cloudwatch_cli`],
//! [`crate::aws_xray_cli`]). What each service keeps is its own — the SESSION the line runs in and
//! WHICH credential the call is signed with.
//!
//! Nothing here builds a client, resolves a name, opens a socket or starts a process. The client
//! these functions are HANDED is the one this workspace constructs for that hop
//! ([`crate::ssm_client`]), whose HTTP client IS the emulator's own in-process callback
//! (`smithy_server_runtime::EmbeddedEmulator::http_client`): a `send()` on it is dispatched inside
//! this process to the emulated Systems Manager service and reaches nothing off it — the SDK's own
//! HTTPS stack is not even compiled in (`aws-sdk-ssm` is declared `default-features = false`), and
//! the endpoint URL that client carries is addressing for that transport rather than a host, built
//! from the Region alone. So the Region a command line names selects an endpoint of THIS emulator
//! and can never be an address, and the parameter a command line names is a parameter of this
//! emulator.

use crate::aws_cli_options::{
    requested_printing, switches_of, CommandLine, OutputFormat, ResponseQuery, GLOBAL_PARAMETERS,
};

/// The CLI's command GROUP this program answers for: `aws ssm`, the commands of AWS Systems
/// Manager.
pub const SSM_COMMAND_GROUP: &str = "ssm";

/// The commands of that group this program performs, as the CLI spells them: `get-parameter` and
/// its BATCH form `get-parameters`. SOURCE: the `aws ssm` command reference. Every other command
/// of the group — and every other group — is one this program performs nothing of.
pub const PERFORMED_SSM_COMMANDS: [&str; 2] = [GET_PARAMETER_COMMAND, GET_PARAMETERS_COMMAND];

/// `get-parameter`, which reads ONE parameter, and `get-parameters`, which "gets information about
/// one or more parameters" in a single call — the form a program that takes SEVERAL settings from
/// the parameter store is written with.
const GET_PARAMETER_COMMAND: &str = "get-parameter";
const GET_PARAMETERS_COMMAND: &str = "get-parameters";

/// The API operations those commands call, as the CLI names them in its account of a refusal.
pub const GET_PARAMETER_OPERATION: &str = "GetParameter";
pub const GET_PARAMETERS_OPERATION: &str = "GetParameters";

/// "`--name` (string) The name or Amazon Resource Name (ARN) of the parameter that you want to
/// query" (`GetParameter$Name`, required).
const NAME_PARAMETER: &str = "name";

/// "`--names` (list) The names or Amazon Resource Names (ARNs) of the parameters that you want to
/// query" (`GetParameters$Names`, required) — a list, so it takes the words after it.
const NAMES_PARAMETER: &str = "names";

/// How many parameters ONE batch read may name: the maximum that member's own list takes
/// (`GetParameters$Names` is `@length(min: 1, max: 10)`,
/// `smithy_query(query="operation",operation="GetParameters")`). A line naming more is one the
/// service itself would refuse, so it is not an invocation this program performs — and it is what
/// bounds how many reads one command line can ask for.
const MAX_BATCH_NAMES: usize = 10;

/// "`--with-decryption` | `--no-with-decryption` (boolean) Return decrypted values for secure
/// string parameters" (`GetParameter$WithDecryption`) — a switch, so it carries no value.
const WITH_DECRYPTION_PARAMETER: &str = "with-decryption";
const WITHOUT_DECRYPTION_PARAMETER: &str = "no-with-decryption";

/// What ONE `aws ssm get-parameter` command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetParameterCall {
    /// The parameter the line named.
    pub name: String,
    /// Whether the line asked for the decrypted value.
    pub with_decryption: bool,
    /// `--region`, and `None` for a line naming none.
    pub region: Option<String>,
    /// `--output`, the format the answer is printed in.
    pub output: OutputFormat,
    /// `--query`, the selection of the answer that is printed, and `None` for a line naming none
    /// — whose answer is printed whole.
    pub query: Option<ResponseQuery>,
}

/// What the command line `arguments` — the words AFTER the program name — asks of the CLI's
/// Systems Manager commands, or `None` for every invocation this program performs nothing of.
///
/// It performs [`GET_PARAMETER_COMMAND`] over the parameters that command takes and the options
/// every command takes. Every other command of the group, every other parameter, a line naming no
/// parameter, and one asking for the decrypted value and the encrypted one at once, is answered
/// nothing for.
#[must_use]
pub fn requested_get_parameter(arguments: &[String]) -> Option<GetParameterCall> {
    let mut words = arguments.iter().map(String::as_str);
    if words.next()? != SSM_COMMAND_GROUP {
        return None;
    }
    if words.next()? != GET_PARAMETER_COMMAND {
        return None;
    }
    let line = CommandLine::read(
        words,
        &switches_of(&[WITH_DECRYPTION_PARAMETER, WITHOUT_DECRYPTION_PARAMETER]),
        &[],
    )?;
    let mut taken: Vec<&str> = vec![
        NAME_PARAMETER,
        WITH_DECRYPTION_PARAMETER,
        WITHOUT_DECRYPTION_PARAMETER,
    ];
    taken.extend(GLOBAL_PARAMETERS);
    if !line.names_only(&taken) {
        return None;
    }
    if line.carries(WITH_DECRYPTION_PARAMETER) && line.carries(WITHOUT_DECRYPTION_PARAMETER) {
        return None;
    }
    let (output, query) = requested_printing(&line)?;
    Some(GetParameterCall {
        // The name is the one member the call requires, so a line naming none is not an
        // invocation.
        name: line.one(NAME_PARAMETER)?.to_string(),
        with_decryption: line.carries(WITH_DECRYPTION_PARAMETER),
        region: line.region(),
        output,
        query,
    })
}

/// Read the parameter `call` names through `client`, and answer what the CLI prints for the call:
/// the response document — or the selection of it the line asked for — in the format it asked for.
///
/// `client` is the in-process hop described in [the module docs](self): its transport is the
/// emulator's own callback, so the `send()` below dispatches to the emulated Systems Manager
/// service inside this process and reaches nothing off it.
///
/// The Region the line named ([`GetParameterCall::region`]) is the CALLER's to apply: it addresses
/// the client it hands over — which is to say which emulated endpoint of this process that client
/// is built for — exactly as the sibling groups' calls do.
///
/// `Err` carries what the CLI reports about a call the service refused — its own error code and
/// message, in the CLI's words for one ([`crate::aws_cli_options::service_answered`]).
pub async fn read_parameter(
    client: &::aws_sdk_ssm::Client,
    call: &GetParameterCall,
) -> Result<String, String> {
    let answered = client
        .get_parameter()
        .name(&call.name)
        .with_decryption(call.with_decryption)
        .send()
        .await
        .map_err(|error| {
            crate::aws_cli_options::service_answered(GET_PARAMETER_OPERATION, &error)
        })?;
    // The one member the operation answers (`GetParameterResult$Parameter`), carrying the members
    // the service answered and no others.
    let held = answered.parameter();
    let document = ::serde_json::json!({ "Parameter": held_document(held) });
    crate::aws_cli_options::printed_selection(&document, call.output, call.query.as_ref())
}

/// The members of ONE parameter a read answers, as `Parameter` spells them: the members the
/// service answered and no others — one it answered nothing for is absent, never filled in.
///
/// The one projection both reads of this module go through, so a program reading one parameter and
/// one reading several are answered the same members for each.
fn held_document(held: Option<&::aws_sdk_ssm::types::Parameter>) -> ::serde_json::Value {
    use ::aws_sdk_ssm::primitives::DateTimeFormat;

    let mut parameter = ::serde_json::Map::new();
    for (member, value) in [
        ("Name", held.and_then(|held| held.name())),
        (
            "Type",
            held.and_then(|held| held.r#type()).map(|held| held.as_str()),
        ),
        ("Value", held.and_then(|held| held.value())),
        ("Selector", held.and_then(|held| held.selector())),
        ("SourceResult", held.and_then(|held| held.source_result())),
        ("ARN", held.and_then(|held| held.arn())),
        ("DataType", held.and_then(|held| held.data_type())),
    ] {
        if let Some(value) = value {
            parameter.insert(
                member.to_string(),
                ::serde_json::Value::String(value.to_string()),
            );
        }
    }
    if let Some(version) = held.map(|held| held.version()).filter(|version| *version != 0) {
        parameter.insert(
            "Version".to_string(),
            ::serde_json::Value::Number(version.into()),
        );
    }
    if let Some(stamped) = held
        .and_then(|held| held.last_modified_date())
        .and_then(|at| at.fmt(DateTimeFormat::DateTime).ok())
    {
        parameter.insert(
            "LastModifiedDate".to_string(),
            ::serde_json::Value::String(stamped),
        );
    }
    ::serde_json::Value::Object(parameter)
}

/// What ONE `aws ssm get-parameters` command line asks for — the BATCH read, which "gets
/// information about one or more parameters" in a single call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetParametersCall {
    /// The parameters the line named, in the order it wrote them.
    pub names: Vec<String>,
    /// Whether the line asked for the decrypted values.
    pub with_decryption: bool,
    /// `--region`, and `None` for a line naming none.
    pub region: Option<String>,
    /// `--output`, the format the answer is printed in.
    pub output: OutputFormat,
    /// `--query`, the selection of the answer that is printed, and `None` for a line naming none
    /// — whose answer is printed whole.
    pub query: Option<ResponseQuery>,
}

/// What the command line `arguments` asks of [`GET_PARAMETERS_COMMAND`], or `None` for every
/// invocation this program performs nothing of: another command of the group, a parameter outside
/// the ones that command takes, a line naming no parameter at all, one naming more than that
/// member's list takes ([`MAX_BATCH_NAMES`]), and one asking for the decrypted values and the
/// stored ones at once.
#[must_use]
pub fn requested_get_parameters(arguments: &[String]) -> Option<GetParametersCall> {
    let mut words = arguments.iter().map(String::as_str);
    if words.next()? != SSM_COMMAND_GROUP {
        return None;
    }
    if words.next()? != GET_PARAMETERS_COMMAND {
        return None;
    }
    let line = CommandLine::read(
        words,
        &switches_of(&[WITH_DECRYPTION_PARAMETER, WITHOUT_DECRYPTION_PARAMETER]),
        &[NAMES_PARAMETER],
    )?;
    let mut taken: Vec<&str> = vec![
        NAMES_PARAMETER,
        WITH_DECRYPTION_PARAMETER,
        WITHOUT_DECRYPTION_PARAMETER,
    ];
    taken.extend(GLOBAL_PARAMETERS);
    if !line.names_only(&taken) {
        return None;
    }
    if line.carries(WITH_DECRYPTION_PARAMETER) && line.carries(WITHOUT_DECRYPTION_PARAMETER) {
        return None;
    }
    let (output, query) = requested_printing(&line)?;
    let names = line.many(NAMES_PARAMETER)?;
    if names.len() > MAX_BATCH_NAMES {
        return None;
    }
    Some(GetParametersCall {
        // The names are the one member the call requires, so a line naming none is not an
        // invocation.
        names: names.to_vec(),
        with_decryption: line.carries(WITH_DECRYPTION_PARAMETER),
        region: line.region(),
        output,
        query,
    })
}

/// Read the parameters `call` names through `client`, and answer what the CLI prints for the call:
/// the response document — or the selection of it the line asked for — in the format it asked for.
///
/// Both members the operation answers are in it: "a list of details for a parameter"
/// (`GetParametersResult$Parameters`) and "a list of parameters that aren't formatted correctly or
/// don't run during an execution" (`GetParametersResult$InvalidParameters`) — which is how a
/// program reading several settings at once sees WHICH of them the account does not hold, since
/// that read is not refused for them.
///
/// `client` is the in-process hop described in [the module docs](self), and `Err` carries what the
/// CLI reports about a call the service refused, exactly as the single read's does.
pub async fn read_parameters(
    client: &::aws_sdk_ssm::Client,
    call: &GetParametersCall,
) -> Result<String, String> {
    let answered = client
        .get_parameters()
        .set_names(Some(call.names.clone()))
        .with_decryption(call.with_decryption)
        .send()
        .await
        .map_err(|error| {
            crate::aws_cli_options::service_answered(GET_PARAMETERS_OPERATION, &error)
        })?;
    let parameters: Vec<::serde_json::Value> = answered
        .parameters()
        .iter()
        .map(|held| held_document(Some(held)))
        .collect();
    let invalid: Vec<::serde_json::Value> = answered
        .invalid_parameters()
        .iter()
        .map(|name| ::serde_json::Value::String(name.clone()))
        .collect();
    let document = ::serde_json::json!({
        "Parameters": parameters,
        "InvalidParameters": invalid,
    });
    crate::aws_cli_options::printed_selection(&document, call.output, call.query.as_ref())
}

#[cfg(test)]
mod tests {
    use super::{requested_get_parameter, GetParameterCall};
    use crate::aws_cli_options::{OutputFormat, ResponseQuery};

    /// The words of a command line after the program name, as a session hands them to a program.
    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(ToString::to_string).collect()
    }

    /// One call reading `name` with no other option named.
    fn call(name: &str) -> GetParameterCall {
        GetParameterCall {
            name: name.to_string(),
            with_decryption: false,
            region: None,
            output: OutputFormat::default(),
            query: None,
        }
    }

    /// RULE: `aws ssm get-parameter` over the parameters that command takes is what this program
    /// performs of the Systems Manager group, and every other invocation is one it answers nothing
    /// for — so the session reports it as a command it could not run rather than as a call.
    ///
    /// The rows differ along what the rule generalises over: how the parameter is addressed (a
    /// name, a path, an ARN), the two spellings of a value, the switch and its negation, and the
    /// options that decide how the answer is printed.
    #[test]
    fn the_invocations_this_program_performs() {
        // (case, the arguments after `aws`, what it asks for)
        let rows: [(&str, &str, Option<GetParameterCall>); 12] = [
            (
                "a parameter addressed by name",
                "ssm get-parameter --name mode",
                Some(call("mode")),
            ),
            (
                "a parameter addressed by path, written with an equals sign",
                "ssm get-parameter --name=/flint/prod/latency-mode",
                Some(call("/flint/prod/latency-mode")),
            ),
            (
                "a parameter addressed by ARN",
                "ssm get-parameter --name arn:aws:ssm:us-west-2:000000000000:parameter/flint/mode",
                Some(call(
                    "arn:aws:ssm:us-west-2:000000000000:parameter/flint/mode",
                )),
            ),
            (
                "the decrypted value asked for",
                "ssm get-parameter --name /flint/secret --with-decryption",
                Some(GetParameterCall {
                    with_decryption: true,
                    ..call("/flint/secret")
                }),
            ),
            (
                "the switch's negation, which asks for the stored value",
                "ssm get-parameter --name /flint/secret --no-with-decryption",
                Some(call("/flint/secret")),
            ),
            (
                "the answer printed as tab-separated values",
                "ssm get-parameter --name /flint/mode --output text",
                Some(GetParameterCall {
                    output: OutputFormat::Text,
                    ..call("/flint/mode")
                }),
            ),
            (
                // `--query` SELECTS part of the answer: the expression is evaluated over the
                // response document, so the line is an invocation whose answer is that selection.
                "a line asking for one member of the answer to be selected",
                "ssm get-parameter --name /flint/mode --query Parameter.Value --output text",
                Some(GetParameterCall {
                    output: OutputFormat::Text,
                    query: ResponseQuery::read("Parameter.Value"),
                    ..call("/flint/mode")
                }),
            ),
            (
                "a line whose selection the query language does not accept",
                "ssm get-parameter --name /flint/mode --query Parameter..Value",
                None,
            ),
            (
                "another command of the group",
                "ssm put-parameter --name /flint/mode --value degraded",
                None,
            ),
            (
                // The BATCH read is its own invocation ([`requested_get_parameters`]), so the
                // single read is answered nothing for it.
                "the batch read of the same group",
                "ssm get-parameters --names /flint/mode",
                None,
            ),
            ("a line naming no parameter", "ssm get-parameter", None),
            (
                "a line asking for the decrypted value and the stored one at once",
                "ssm get-parameter --name /flint/secret --with-decryption --no-with-decryption",
                None,
            ),
        ];
        for (case, line, expected) in rows {
            let asked = requested_get_parameter(&words(line));
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
    }

    /// RULE: `aws ssm get-parameters` reads the parameters its `--names` list names in ONE call,
    /// over the same options the single read takes — the form a program that takes SEVERAL
    /// settings from the parameter store is written with — and every other invocation is one this
    /// program answers nothing for.
    ///
    /// The rows differ along what the rule generalises over: how many parameters the list names,
    /// how the list is written (words after the option, a value joined with an equals sign), the
    /// switch and its negation, the options that decide how the answer is printed, and the forms
    /// that are no invocation of this command.
    #[test]
    fn the_batch_invocations_this_program_performs() {
        /// One call reading `names` with no other option named.
        fn call(names: &[&str]) -> super::GetParametersCall {
            super::GetParametersCall {
                names: names.iter().map(|name| (*name).to_string()).collect(),
                with_decryption: false,
                region: None,
                output: OutputFormat::default(),
                query: None,
            }
        }
        // (case, the arguments after `aws`, what it asks for)
        let rows: [(&str, &str, Option<super::GetParametersCall>); 10] = [
            (
                "one parameter",
                "ssm get-parameters --names /flint/mode",
                Some(call(&["/flint/mode"])),
            ),
            (
                "two parameters, the words after the option",
                "ssm get-parameters --names /flint/mode /flint/publish",
                Some(call(&["/flint/mode", "/flint/publish"])),
            ),
            (
                "a list written with an equals sign",
                "ssm get-parameters --names=/flint/mode",
                Some(call(&["/flint/mode"])),
            ),
            (
                "the decrypted values asked for, with the answer selected and printed as text",
                "ssm get-parameters --names /flint/secret /flint/mode --with-decryption \
                 --query Parameters[*].Value --output text",
                Some(super::GetParametersCall {
                    with_decryption: true,
                    output: OutputFormat::Text,
                    query: ResponseQuery::read("Parameters[*].Value"),
                    ..call(&["/flint/secret", "/flint/mode"])
                }),
            ),
            (
                "another Region, with the pager turned off",
                "ssm get-parameters --names /flint/mode --region eu-west-1 --no-cli-pager",
                Some(super::GetParametersCall {
                    region: Some("eu-west-1".to_string()),
                    ..call(&["/flint/mode"])
                }),
            ),
            ("a line naming no parameter", "ssm get-parameters", None),
            (
                "the single read of the same group",
                "ssm get-parameter --name /flint/mode",
                None,
            ),
            (
                "a parameter this command does not take",
                "ssm get-parameters --names /flint/mode --path /flint",
                None,
            ),
            (
                // The maximum that member's own list takes, and one past it: the second is a line
                // the service itself would refuse, so no call is read out of it.
                "as many parameters as the list takes",
                "ssm get-parameters --names a b c d e f g h i j",
                Some(call(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"])),
            ),
            (
                "one parameter more than the list takes",
                "ssm get-parameters --names a b c d e f g h i j k",
                None,
            ),
        ];
        for (case, line, expected) in rows {
            let asked = super::requested_get_parameters(&words(line));
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
    }
}
