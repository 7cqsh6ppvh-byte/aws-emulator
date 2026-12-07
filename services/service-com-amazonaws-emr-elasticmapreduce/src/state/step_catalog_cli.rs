// SPDX-License-Identifier: CC0-1.0

//! The AWS CLI's DATA CATALOG READS a node's command line asks for, really made against this
//! emulator's own AWS Glue Data Catalog as the role the work runs as.
//!
//! # The rule this module implements
//!
//! "command-runner.jar … lets you run commands on your cluster" (Amazon EMR documentation), so
//! a `command-runner.jar` step's arguments are a command line and what that command line does
//! is the step's own work — and a command line reaches a service of the account through the AWS
//! CLI, which "provides direct access to the public APIs of Amazon Web Services" one command at
//! a time. A line that asks the CLI for a Data Catalog read therefore MAKES that call: the
//! command prints the service's own answer on standard output and exits zero, or reports the
//! service's own refusal on standard ERROR and exits with the status the CLI gives a command
//! whose service answered an error. Neither stream and neither status is this emulator's
//! invention — a command that made no call reports that it made none, and never prints an answer
//! nothing served.
//!
//! WHO makes it is the role the work runs as — "Also called instance profile and Amazon EC2
//! role. An IAM role for an Amazon EMR cluster. The Amazon EC2 instances of the cluster assume
//! this role" (`RunJobFlow$JobFlowRole` doc), or the step's own runtime role where it carries
//! one ([`super::instance_profile_credentials`]) — so the call is SIGNED as a session of that
//! role and the Data Catalog authorizes it against the permissions in force on it, an explicit
//! `Deny` final, exactly as it authorizes any other signed request. That is what makes a
//! least-privilege estate observable from inside a cluster: a node whose instance role is denied
//! the action is REFUSED, the refusal is what the command wrote on standard error, and the file
//! a later stage of the same line carries to Amazon S3 holds it.
//!
//! The refusal's CODE and SENTENCE are the catalog's own, read off the answer it served and
//! wrapped in the one sentence the CLI reports a service's refusal in
//! ([`::service_common::aws_s3_cli::service_answered`]): nothing here words a refusal, and
//! nothing here takes an authorization decision — the service that serves the call does both.
//!
//! # Where the call goes
//!
//! Over the framework's in-process callback, through the one HOST-MADE AWS API call this
//! workspace has
//! ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::aws_api`], the same
//! seam a submitted Spark application's own calls are made through, [`super::spark_step_run`]):
//! the request the called service's protocol binds, signed and dispatched inside this process to
//! the emulated Data Catalog. No host name is resolved, no socket is opened and no call can
//! leave the process; no host command, process or shell is started here or anywhere this calls.
//! The credential is held HERE and never reaches the command: it is in no variable of the
//! session, in no file of its tree and in nothing this program writes.
//!
//! An environment that holds NO credential makes no call at all and reports the CLI's own
//! [`NO_CREDENTIAL_LOCATED`] — never a read made with a credential the cluster's instances do
//! not hold.
//!
//! # What it performs nothing of
//!
//! This module is ONE PROGRAM of the session a node's command line runs in
//! ([`::service_common::posix_shell_session`], whose catalog of session-local utilities and
//! whose bounds are stated there): the AWS CLI, asked for the Data Catalog READS below
//! ([`PERFORMED_GLUE_COMMANDS`]) and for nothing else. A line naming another command of the
//! group, leaving a required parameter out, carrying a parameter outside the ones its command
//! takes (every such parameter changes what the call is), or written in a form the shared
//! reading of a CLI line does not accept ([`::service_common::aws_cli_options`]) is answered
//! `None` — a command the session reports it could not run, and a step that then reports its
//! work was not run, rather than a call of this emulator's choosing.
//!
//! # Bounds
//!
//! Every bound is this emulator's and none is reachable from the command: the whole wall clock
//! one command's catalog calls may spend ([`TRANSFER_BUDGET`], a span of this command's own
//! beside the one its transfers spend, so a command line cannot hold the operation performing it
//! for longer however many reads it asks for), and the request and answer sizes the seam itself
//! enforces. A call with nothing left of that span is not made, and the command reports the
//! bound that stopped it rather than an answer nothing received.

use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::aws_api::{
    Answer, AwsAccess, Refusal,
};
use ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::execution_role_session::execution_role_identity;
use ::service_common::aws_cli_options::{
    printed_selection, requested_printing, switches_of, CommandLine, OutputFormat, ResponseQuery,
    COMMAND_ERROR, COMMAND_SERVICE_ERROR, COMMAND_SUCCEEDED, GLOBAL_PARAMETERS,
};
use ::service_common::aws_s3_cli::service_answered;
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};

use super::*;

/// The CLI's command GROUP this program answers for: `aws glue`, the commands of AWS Glue.
const GLUE_COMMAND_GROUP: &str = "glue";

/// The token the seam addresses that service by — its SDK id lower-cased, which is also the word
/// the CLI names the group by.
const GLUE_SERVICE_TOKEN: &str = GLUE_COMMAND_GROUP;

/// What the CLI reports for an answer naming no error code at all, as every reading of a
/// service's refusal in this workspace reports one
/// ([`::service_common::aws_s3_cli::store_answered`]).
const UNNAMED_CODE: &str = "Unknown";

/// What a command reports for an answer it could not read as the service's own response
/// document. It is the CLI's own failure rather than the service's, so the command exits
/// [`COMMAND_ERROR`].
const UNREADABLE_ANSWER: &str = "The service's answer could not be read as a response document.";

/// What KIND of value one parameter carries, which is what the input document holds for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    /// A string, the form every named value of these commands takes but one.
    Text,
    /// A COUNT: the page size `MaxResults` carries, which the model types as an integer, so the
    /// document carries a number. A value that is no integer is no value of this parameter, so
    /// the line carrying it is not an invocation of the command.
    Count,
}

impl ValueKind {
    /// `written` as the input document carries it, or `None` for text that is no value of this
    /// kind at all.
    fn value(self, written: &str) -> Option<::serde_json::Value> {
        match self {
            Self::Text => Some(::serde_json::Value::String(written.to_string())),
            Self::Count => Some(::serde_json::Value::from(written.parse::<i32>().ok()?)),
        }
    }
}

/// One parameter a Data Catalog command takes: how the CLI spells it, the input member it
/// carries, what kind of value it is, and whether the command takes it as required.
#[derive(Debug, Clone, Copy)]
struct Parameter {
    /// The parameter as the CLI spells it, without its dashes — the form the shared reading of a
    /// command line holds a named value under.
    named: &'static str,
    /// The input member it carries, as the called operation's own model names it.
    member: &'static str,
    kind: ValueKind,
    /// Set for a member the model marks `@required`: a line leaving it out is a line the CLI
    /// refuses before it makes any call.
    required: bool,
}

/// One required string parameter.
const fn required(named: &'static str, member: &'static str) -> Parameter {
    Parameter {
        named,
        member,
        kind: ValueKind::Text,
        required: true,
    }
}

/// One optional string parameter.
const fn optional(named: &'static str, member: &'static str) -> Parameter {
    Parameter {
        named,
        member,
        kind: ValueKind::Text,
        required: false,
    }
}

/// One optional page-size parameter.
const fn page_size() -> Parameter {
    Parameter {
        named: "max-results",
        member: "MaxResults",
        kind: ValueKind::Count,
        required: false,
    }
}

/// One command of the group this program performs: the word the CLI spells it with, the
/// operation it calls, and the parameters that operation's input takes.
#[derive(Debug, Clone, Copy)]
struct Command {
    named: &'static str,
    /// The operation, spelled as the service's own model spells it, which is also how the CLI
    /// names it in its account of a refusal.
    operation: &'static str,
    parameters: &'static [Parameter],
}

/// The commands of the group this program performs: the Data Catalog READS, as the CLI spells
/// them — `get-databases` ("lists all databases defined in a given Data Catalog"),
/// `get-database` ("retrieves the definition of a specified database"), `get-tables` ("retrieves
/// the definitions of some or all of the tables in a given Database") and `get-table`
/// ("retrieves the Table definition in a Data Catalog for a specified table").
///
/// SOURCE of each command's parameters: the input members the operation's own model declares
/// (`smithy_query(query="operation", operation="GetDatabases,GetDatabase,GetTables,GetTable")`
/// over `services/service-com-amazonaws-glue-awsglue/smithy-model/`), with the members an
/// invocation of this emulator's catalog carries. A member this list does not name is a
/// parameter no invocation here takes, and every other command of the group — and every other
/// group — is one this program performs nothing of.
const PERFORMED_GLUE_COMMANDS: [Command; 4] = [
    Command {
        named: "get-databases",
        operation: "GetDatabases",
        parameters: &[
            optional("catalog-id", "CatalogId"),
            optional("next-token", "NextToken"),
            page_size(),
        ],
    },
    Command {
        named: "get-database",
        operation: "GetDatabase",
        parameters: &[required("name", "Name"), optional("catalog-id", "CatalogId")],
    },
    Command {
        named: "get-tables",
        operation: "GetTables",
        parameters: &[
            required("database-name", "DatabaseName"),
            optional("catalog-id", "CatalogId"),
            optional("expression", "Expression"),
            optional("next-token", "NextToken"),
            page_size(),
        ],
    },
    Command {
        named: "get-table",
        operation: "GetTable",
        parameters: &[
            required("database-name", "DatabaseName"),
            required("name", "Name"),
            optional("catalog-id", "CatalogId"),
        ],
    },
];

/// What ONE `aws glue` command line asks for: the call it carries and what the CLI prints of the
/// answer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CatalogCall {
    /// The operation called, as the service's model spells it.
    operation: &'static str,
    /// Its input document, holding the members the line named and no others.
    input: ::serde_json::Value,
    /// `--region`, and `None` for a line naming none — addressed to the Region the request that
    /// performs the work was addressed to.
    region: Option<String>,
    /// `--output`, the format the answer is printed in.
    output: OutputFormat,
    /// `--query`, the selection of the answer that is printed.
    query: Option<ResponseQuery>,
}

/// What the command line `arguments` — the words AFTER the program name — asks of the CLI's Data
/// Catalog commands, or `None` for every invocation this program performs nothing of (see the
/// module docs).
fn requested(arguments: &[String]) -> Option<CatalogCall> {
    let mut words = arguments.iter().map(String::as_str);
    if words.next()? != GLUE_COMMAND_GROUP {
        return None;
    }
    let named = words.next()?;
    let command = PERFORMED_GLUE_COMMANDS
        .iter()
        .find(|command| command.named == named)?;
    let line = CommandLine::read(words, &switches_of(&[]), &[])?;
    let taken: Vec<&str> = command
        .parameters
        .iter()
        .map(|parameter| parameter.named)
        .chain(GLOBAL_PARAMETERS)
        .collect();
    if !line.names_only(&taken) {
        return None;
    }
    let mut input = ::serde_json::Map::new();
    for parameter in command.parameters {
        match line.one(parameter.named) {
            Some(written) => {
                input.insert(parameter.member.to_string(), parameter.kind.value(written)?);
            }
            None if parameter.required => return None,
            None => {}
        }
    }
    let (output, query) = requested_printing(&line)?;
    Some(CatalogCall {
        operation: command.operation,
        input: ::serde_json::Value::Object(input),
        region: line.region(),
        output,
        query,
    })
}

/// The AWS CLI's Data Catalog reads as the environment of one command line provides them.
///
/// Built per command ([`step_catalog_cli`]), which is what gives each command its own span
/// ([`TRANSFER_BUDGET`]).
#[derive(Clone)]
pub struct StepCatalogCli {
    /// What the calls are made through: the in-process seam, signing as what the work presents —
    /// a session of the role it runs as, or, where no session could be minted for that role, the
    /// credential the framework hands this emulator's handlers, as every other in-process call
    /// between two emulated services does.
    ///
    /// `None` where the environment holds NO credential: the cluster's instances obtained none
    /// for their instance profile, so no call is made at all
    /// ([`super::instance_profile_credentials`]).
    access: Option<AwsAccess>,
    /// The Region a call is made in for a line naming none, which is the one the request that
    /// performs the work was addressed to.
    region: String,
    /// How much of [`TRANSFER_BUDGET`] this command's calls have already SPENT, held behind a
    /// handle every clone of this program shares — it is one command making one command's
    /// calls, so they spend one budget between them. What is counted is what the calls TAKE
    /// rather than the span since the command started ([`TRANSFER_BUDGET`]).
    spent: ::std::sync::Arc<::std::sync::Mutex<Duration>>,
}

/// Written by hand rather than derived: the environment trait requires it, and what this names
/// is the program rather than the credential it holds, which belongs in no log.
impl ::std::fmt::Debug for StepCatalogCli {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter.debug_struct("StepCatalogCli").finish()
    }
}

/// The Data Catalog commands one command of the work `session_name` names gets, presenting
/// `credentials` on every call they make — `None` where there is no async runtime to dispatch a
/// call on, in which case the command reaches no catalog at all and the session reports it as a
/// command it could not run.
///
/// `session_name` is the name the session the calls present is opened under — a step's own id,
/// and the node's bootstrap position for a bootstrap action — so the identity a refusal is about
/// names the work that made the call.
#[must_use]
pub fn step_catalog_cli<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    credentials: &StepCredentials,
    session_name: &str,
) -> Option<StepCatalogCli> {
    let access = match credentials {
        // The SESSION of the role the work runs as, through the one mint this workspace has for
        // an execution role's session — the same credential this command's Amazon S3 transfers
        // present ([`super::step_command_transfers`]), so one command line's calls are all made
        // by the same principal. Nothing minted means nothing is known about the role, which is
        // the position every in-process call between two emulated services is in.
        StepCredentials::Role(role_arn) => Some(
            AwsAccess::new(ctx.callback().clone(), region)?.signing_as(execution_role_identity(
                engine,
                ctx.credential_store(),
                role_arn,
                session_name,
                SystemTime::now(),
            )),
        ),
        StepCredentials::Absent => None,
    };
    Some(StepCatalogCli {
        access,
        region: region.to_string(),
        spent: ::std::sync::Arc::new(::std::sync::Mutex::new(Duration::ZERO)),
    })
}

impl EnvironmentPrograms for StepCatalogCli {
    /// The invocations above, for a caller that reports what the command wrote on standard
    /// OUTPUT alone. The session asks [`Self::run_invocation`], which reports both streams
    /// apart; this is the same call with the diagnostics left out.
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let answered = self.answered_for(name, arguments)?;
        Some(ProgramOutcome {
            status: answered.status,
            output: answered.output,
        })
    }

    /// The form the session asks: what the service answered on standard output, or what it
    /// REFUSED on standard error — which is where a command's diagnostics go, so a redirection
    /// of that stream takes the refusal and the stage after it carries the file holding it.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.answered_for(invocation.name, invocation.arguments)
    }
}

impl StepCatalogCli {
    /// What this program answers for the invocation `name` with `arguments`, and `None` for every
    /// name and every form it performs nothing of.
    fn answered_for(&self, name: &str, arguments: &[String]) -> Option<ProgramStreams> {
        if name != OBJECT_CLI_PROGRAM {
            return None;
        }
        Some(self.answered(&requested(arguments)?))
    }

    /// Make ONE read and answer what the CLI reports for it.
    fn answered(&self, call: &CatalogCall) -> ProgramStreams {
        let Some(access) = &self.access else {
            return command_failed(NO_CREDENTIAL_LOCATED);
        };
        let Some(left) = TRANSFER_BUDGET
            .checked_sub(self.spent())
            .filter(|left| !left.is_zero())
        else {
            return command_failed(&spent_span());
        };
        let region = call.region.as_deref().unwrap_or(&self.region);
        let started = ::std::time::Instant::now();
        let made = access.call(
            GLUE_SERVICE_TOKEN,
            call.operation,
            region,
            &call.input.to_string(),
            left,
        );
        self.charge(started.elapsed());
        match made {
            // The call was not made at all, so the CLI reports its own failure and no answer:
            // nothing of the service's is written for a request nothing served.
            Err(refusal) => command_failed(&not_made(&refusal)),
            Ok(answer) => self.reported(call, &answer),
        }
    }

    /// How much of the budget this command's calls have spent so far.
    fn spent(&self) -> Duration {
        *self
            .spent
            .lock()
            .unwrap_or_else(::std::sync::PoisonError::into_inner)
    }

    /// Charge `taken` to it, recovering a guard a panicking call left poisoned: one call must
    /// not stop every later one from being accounted for.
    fn charge(&self, taken: Duration) {
        let mut held = self
            .spent
            .lock()
            .unwrap_or_else(::std::sync::PoisonError::into_inner);
        *held = held.saturating_add(taken);
    }

    /// What the CLI reports for one answer: the service's own response document on standard
    /// output and the status of a call that was made, or the service's own refusal — its code and
    /// its sentence, in the CLI's words for one — on standard error with the status a service
    /// error gives the command.
    fn reported(&self, call: &CatalogCall, answer: &Answer) -> ProgramStreams {
        if !(200..300).contains(&answer.status) {
            let (code, message) = refusal_in(answer);
            return ProgramStreams {
                status: COMMAND_SERVICE_ERROR,
                output: Vec::new(),
                errors: lines_of(&service_answered(call.operation, &code, &message)),
            };
        }
        match printed(call, answer) {
            Ok(document) => ProgramStreams {
                status: COMMAND_SUCCEEDED,
                output: lines_of(&document),
                errors: Vec::new(),
            },
            Err(detail) => command_failed(&detail),
        }
    }
}

/// What the CLI prints for an answer the service served: its response document, with every
/// instant in it written the way the CLI writes one, filtered through the selection the line
/// asked for and in the format it asked for.
fn printed(call: &CatalogCall, answer: &Answer) -> Result<String, String> {
    let mut document = ::serde_json::from_str::<::serde_json::Value>(&answer.body)
        .map_err(|_| UNREADABLE_ANSWER.to_string())?;
    as_dates(&mut document, &answer.instants);
    printed_selection(&document, call.output, call.query.as_ref())
}

/// Rewrite every value `instants` points at into the DATE-TIME text the CLI prints an instant
/// as.
///
/// A JSON protocol carries a timestamp as the seconds since the epoch, and the CLI prints the
/// answer its own SDK handed it, where such a value arrived as that language's instant and is
/// written as a date-time. WHICH values those are is the called operation's model's to say, and
/// it says it on the answer itself ([`Answer::instants`]), so nothing here reads a member name.
fn as_dates(document: &mut ::serde_json::Value, instants: &[::serde_json::Value]) {
    for path in instants {
        let Some(path) = path.as_array() else {
            continue;
        };
        let Some(held) = reached(document, path) else {
            continue;
        };
        let Some(seconds) = held.as_f64() else {
            continue;
        };
        if let Some(text) = date_time_printed(seconds) {
            *held = ::serde_json::Value::String(text);
        }
    }
}

/// The value `path` — the object keys and array indices that reach it from the document's root —
/// names, or `None` when the document holds nothing there.
fn reached<'a>(
    document: &'a mut ::serde_json::Value,
    path: &[::serde_json::Value],
) -> Option<&'a mut ::serde_json::Value> {
    let mut held = document;
    for step in path {
        held = match step {
            ::serde_json::Value::String(key) => held.as_object_mut()?.get_mut(key.as_str())?,
            ::serde_json::Value::Number(index) => {
                let at = usize::try_from(index.as_u64()?).ok()?;
                held.as_array_mut()?.get_mut(at)?
            }
            _ => return None,
        };
    }
    Some(held)
}

/// `seconds` since the epoch as the CLI prints that instant: the date-time rendering this
/// workspace renders an instant with ([`::service_common::date_time_json::date_time_text`]),
/// closed with the ZERO UTC OFFSET rather than `Z` — the form `datetime.isoformat()` writes,
/// which is what the CLI prints for a value its SDK handed it as an instant.
///
/// `None` for a value that is no instant the formatter can express, whose own number then stays
/// as the answer carried it rather than being given a text nothing rendered.
fn date_time_printed(seconds: f64) -> Option<String> {
    let instant = ::aws_smithy_types::DateTime::from_secs_f64(seconds);
    let text = ::service_common::date_time_json::date_time_text(&instant)?;
    Some(format!("{}+00:00", text.strip_suffix('Z')?))
}

/// The CODE and the SENTENCE a refusal carries, read off the answer the service served.
///
/// WHICH class it is, is read the way a client reads it: the shape the answer named in its own
/// header, else the one its document names in the JSON error discriminator, with the namespace
/// and any locator either may carry stripped off
/// ([`::service_common::error_type_locator::shape_named`]). The sentence is the message member
/// that document carries, in either spelling a JSON error envelope writes it under.
fn refusal_in(answer: &Answer) -> (String, String) {
    let document = ::serde_json::from_str::<::serde_json::Value>(&answer.body)
        .unwrap_or(::serde_json::Value::Null);
    let named = answer.error_type.clone().or_else(|| {
        document
            .get(::service_common::error_type_locator::SHAPE_DISCRIMINATOR)
            .and_then(::serde_json::Value::as_str)
            .map(ToString::to_string)
    });
    let code = named
        .as_deref()
        .map(::service_common::error_type_locator::shape_named)
        .and_then(|named| named.split(':').next())
        .map(str::trim)
        .filter(|named| !named.is_empty())
        .unwrap_or(UNNAMED_CODE)
        .to_string();
    let message = ["message", "Message"]
        .into_iter()
        .filter_map(|member| document.get(member))
        .filter_map(::serde_json::Value::as_str)
        .next()
        .unwrap_or_default()
        .to_string();
    (code, message)
}

/// What the CLI reports for a command it could not carry out at all — no credential to sign with,
/// a span already spent, a call the seam did not make: `detail` on standard error, and the status
/// the CLI gives its own failure.
fn command_failed(detail: &str) -> ProgramStreams {
    ProgramStreams {
        status: COMMAND_ERROR,
        output: Vec::new(),
        errors: lines_of(detail),
    }
}

/// What a command with nothing left of [`TRANSFER_BUDGET`] reports: the bound that stopped it,
/// named, rather than an answer nothing received.
fn spent_span() -> String {
    format!(
        "The call was not made because this command's calls ran past the {TRANSFER_BUDGET:?} \
         this emulator gives them."
    )
}

/// What a call the seam did not make reports: why it was not made, as the seam said it.
fn not_made(refusal: &Refusal) -> String {
    let detail = match refusal {
        Refusal::UnknownService => "this emulator reaches no such service".to_string(),
        Refusal::UnknownOperation => "the service's model declares no such operation".to_string(),
        Refusal::RequestTooLarge => "the request is past the size one call may carry".to_string(),
        Refusal::ResponseTooLarge => "the answer is past the size one call may read".to_string(),
        Refusal::TimedOut => "the call did not finish inside the span one command's calls have"
            .to_string(),
        Refusal::NotMade(detail) => detail.clone(),
    };
    format!("The call was not made: {detail}")
}

/// `text` as the LINES one stream of a program carries, with nothing kept for a program that
/// wrote nothing: the session ends each line itself, so a trailing newline is no line of its own.
fn lines_of(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::{requested, CatalogCall};
    use ::service_common::aws_cli_options::{OutputFormat, ResponseQuery};

    /// The words of a command line after the program name, as a session hands them to a program.
    fn words(line: &str) -> Vec<String> {
        ::shell_words::split(line).expect("the line lexes")
    }

    /// One call with no option of the CLI's own named at all.
    fn call(operation: &'static str, input: ::serde_json::Value) -> CatalogCall {
        CatalogCall {
            operation,
            input,
            region: None,
            output: OutputFormat::Json,
            query: None,
        }
    }

    /// RULE: the Data Catalog READS are what this program performs of the `aws glue` group, each
    /// over the input members its own operation declares, and every other invocation is one it
    /// answers nothing for — so the session reports it as a command it could not run rather than
    /// as a call.
    ///
    /// The rows differ along what the rule generalises over: WHICH command of the group, whether
    /// a required parameter is there, the optional members an invocation may carry, the kind of
    /// value a parameter takes, both spellings of a value, the options every command takes, and
    /// the forms that are no invocation of these commands at all.
    #[test]
    fn the_invocations_this_program_performs() {
        // (case, the arguments after `aws`, the call it asks for)
        let rows: Vec<(&str, &str, Option<CatalogCall>)> = vec![
            (
                "the table listing of one database, which is the read a node script makes",
                "glue get-tables --database-name sales",
                Some(call(
                    "GetTables",
                    ::serde_json::json!({ "DatabaseName": "sales" }),
                )),
            ),
            (
                "the same listing with the Region the call is made in named",
                "glue get-tables --database-name sales --region eu-west-1",
                Some(CatalogCall {
                    region: Some("eu-west-1".to_string()),
                    ..call(
                        "GetTables",
                        ::serde_json::json!({ "DatabaseName": "sales" }),
                    )
                }),
            ),
            (
                "a listing filtered, paged and read in another account's catalog",
                "glue get-tables --database-name sales --expression take* --max-results 10 \
                 --catalog-id 111122223333 --next-token page-2",
                Some(call(
                    "GetTables",
                    ::serde_json::json!({
                        "DatabaseName": "sales",
                        "Expression": "take*",
                        "MaxResults": 10,
                        "CatalogId": "111122223333",
                        "NextToken": "page-2",
                    }),
                )),
            ),
            (
                "a page size that is no integer, which is no value of that parameter",
                "glue get-tables --database-name sales --max-results plenty",
                None,
            ),
            (
                "the listing with its required member left out",
                "glue get-tables",
                None,
            ),
            (
                "one table's definition",
                "glue get-table --database-name sales --name takings",
                Some(call(
                    "GetTable",
                    ::serde_json::json!({ "DatabaseName": "sales", "Name": "takings" }),
                )),
            ),
            (
                "one table's definition with a member of it left out",
                "glue get-table --database-name sales",
                None,
            ),
            (
                "the database listing, which takes no required member at all",
                "glue get-databases",
                Some(call("GetDatabases", ::serde_json::json!({}))),
            ),
            (
                "one database's definition, with its value written with an equals sign",
                "glue get-database --name=sales",
                Some(call("GetDatabase", ::serde_json::json!({ "Name": "sales" }))),
            ),
            (
                "the answer asked for as tab-separated values",
                "glue get-databases --output text",
                Some(CatalogCall {
                    output: OutputFormat::Text,
                    ..call("GetDatabases", ::serde_json::json!({}))
                }),
            ),
            (
                "one member of the answer selected",
                "glue get-tables --database-name sales --query TableList[0].Name --output text",
                Some(CatalogCall {
                    output: OutputFormat::Text,
                    query: ResponseQuery::read("TableList[0].Name"),
                    ..call(
                        "GetTables",
                        ::serde_json::json!({ "DatabaseName": "sales" }),
                    )
                }),
            ),
            (
                "a line whose selection the query language does not accept",
                "glue get-tables --database-name sales --query TableList[0",
                None,
            ),
            (
                "a parameter this command does not take",
                "glue get-tables --database-name sales --transaction-id t-1",
                None,
            ),
            (
                "an operand, which these commands do not take",
                "glue get-tables sales",
                None,
            ),
            (
                "another command of the same group",
                "glue create-database --database-input Name=sales",
                None,
            ),
            (
                "another command group spelled with one of these commands",
                "dynamodb get-tables --database-name sales",
                None,
            ),
            ("the group named on its own", "glue", None),
        ];
        for (case, line, expected) in rows {
            let asked = requested(&words(line));
            assert_eq!(
                asked, expected,
                "case {case:?}: expected {expected:?}, got {asked:?}"
            );
        }
    }

    /// RULE: a line carrying no words at all is no invocation either — the reading never reaches
    /// past the words it was given.
    #[test]
    fn a_line_with_no_words_is_no_invocation() {
        let asked = requested(&[]);
        assert!(
            asked.is_none(),
            "expected no call to be read from an empty line, got {asked:?}"
        );
    }

    /// RULE: an instant the answer carries as the seconds since the epoch is printed as the
    /// date-time the CLI prints one as — the zero-offset form, not `Z`.
    ///
    /// The rows differ along what the rule generalises over: where in the document the instant
    /// sits (a member, an element of a list), and a value that is no instant at all.
    #[test]
    fn an_instant_is_printed_as_the_date_time_the_cli_writes() {
        let mut document = ::serde_json::json!({
            "TableList": [{ "Name": "takings", "CreateTime": 1_700_000_000 }],
            "Marker": "page-2",
        });
        let instants = vec![
            ::serde_json::json!(["TableList", 0, "CreateTime"]),
            // A path the document holds nothing at, and one whose value is no number: neither is
            // rewritten.
            ::serde_json::json!(["TableList", 0, "UpdateTime"]),
            ::serde_json::json!(["Marker"]),
        ];
        super::as_dates(&mut document, &instants);
        let printed = document["TableList"][0]["CreateTime"].as_str();
        assert_eq!(
            printed,
            Some("2023-11-14T22:13:20+00:00"),
            "expected the instant printed as a date-time, got {printed:?}"
        );
        assert_eq!(
            document["Marker"].as_str(),
            Some("page-2"),
            "expected a value that is no instant to be left as it was, got {document}"
        );
    }
}
