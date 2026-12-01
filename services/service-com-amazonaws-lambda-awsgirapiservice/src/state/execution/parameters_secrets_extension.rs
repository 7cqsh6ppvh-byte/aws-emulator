// SPDX-License-Identifier: CC0-1.0

//! The EXTENSION SURFACE an execution environment serves INSIDE itself: the HTTP endpoint the
//! AWS Parameters and Secrets Lambda Extension publishes on a loopback port of the sandbox.
//!
//! # Why an environment serves it
//!
//! An extension is delivered to a function as a LAYER, and the one Lambda publishes for reading
//! secrets and parameters runs an HTTP server inside the execution environment: the documented
//! way a handler reads a secret with it is to `GET
//! http://localhost:2773/secretsmanager/get?secretId=<id>` with the environment's own session
//! token in a header (AWS Secrets Manager User Guide, "Use AWS Secrets Manager secrets in AWS
//! Lambda functions", and AWS Systems Manager User Guide for the parameter path beside it). So
//! the endpoint is part of the ENVIRONMENT a function with that layer runs in, exactly as the
//! runtime API ([`super::runtime_api`]) and the environment's own metadata service
//! ([`super::instance_metadata`]) are — and like them it is answered by the HOST, by text
//! comparison of the address, with no name resolved and no socket opened.
//!
//! It is served exactly where that extension RUNS: in an environment whose mounted layers
//! include a version Lambda publishes the extension as
//! ([`crate::state::published_layers::names_the_parameters_and_secrets_extension`]). An
//! environment that mounts none runs no such server, so the address is one nothing in the
//! sandbox answers, which is what a handler dialling it is told
//! ([`super::guest_http`]).
//!
//! # What it serves, and as whom
//!
//! Nothing is held here and nothing is synthesised: the extension is a PROXY, so each read is
//! performed by CALLING the service that holds the value — `GetSecretValue` of Secrets Manager
//! for the secret path, `GetParameter` of Systems Manager for the parameter path — through the
//! very seam the handler's own SDK calls go through ([`super::aws_api::AwsAccess`]). The call
//! is therefore signed as the session of the function's execution role and decided by that
//! service against the policies in force on that role, which is the per-secret boundary the
//! extension enforces: a read the role is granted answers that secret's own stored value, and
//! a read it is not is refused by Secrets Manager itself.
//!
//! A read presents the token the environment exports in [`TOKEN_HEADER`]
//! (`AWS_SESSION_TOKEN`), and the presented value has to BE that token: a read presenting none,
//! presenting anything else, or made in an environment that holds no such token to compare one
//! against is refused before any path is read, so nothing is served to a caller whose credential
//! was not checked.
//!
//! What a request this interface does not serve is answered with is ONE sentence
//! ([`UNSERVED_BODY`]) — fixed text with no variable part, so nothing of the request or of this
//! emulator's state reaches it — beside the status and, where a service refused the read, the
//! CLASS that service named, in the header a client of this interface reads an error class
//! from. That is what distinguishes "not permitted" from "not found" to a caller of the
//! extension, so both are reported as the serving service worded them.

use ::std::collections::BTreeMap;
use ::std::time::Duration;

use ::serde_json::{json, Map, Value};
use ::service_common::data_plane_addressing::{addressed_port, names_the_loopback_interface};

use super::aws_api::{AwsAccess, CallerIdentity};
use super::guest_http::Answered;
use super::runtime_api::{header, FunctionFacts, Reached, Requested};

/// The PORT the extension publishes its endpoint on inside the execution environment, which is
/// the port the documented read addresses (`http://localhost:2773/...`, the guide section in
/// this module's header).
pub const EXTENSION_PORT: i32 = 2773;

/// The SCHEME the extension's endpoint is reached over: it serves plaintext HTTP on a loopback
/// port of the sandbox, so a URL naming any other scheme addresses something else.
const EXTENSION_SCHEME: &str = "http";

/// The header a read presents the environment's own session token in, as the guide requires:
/// the value of `AWS_SESSION_TOKEN`, which is the credential variable a managed runtime exports
/// to the handler ([`super::credential_variables`]).
pub const TOKEN_HEADER: &str = "X-Aws-Parameters-Secrets-Token";

/// The path a SECRET is read at.
const SECRET_PATH: &str = "/secretsmanager/get";

/// The query parameters that read takes, each the identifier or version selector of the secret
/// to read.
const SECRET_ID: &str = "secretId";
const SECRET_VERSION_ID: &str = "versionId";
const SECRET_VERSION_STAGE: &str = "versionStage";

/// The path a PARAMETER is read at.
const PARAMETER_PATH: &str = "/systemsmanager/parameters/get";

/// The query parameters that read takes: which parameter, which version or label of it, and
/// whether its value is decrypted.
const PARAMETER_NAME: &str = "name";
const PARAMETER_VERSION: &str = "version";
const PARAMETER_LABEL: &str = "label";
const PARAMETER_WITH_DECRYPTION: &str = "withDecryption";

/// The service and the operation each of those two paths reads THROUGH, under the service
/// token a call of this seam names one by ([`super::aws_api::reachable_services`]).
const SECRETS_MANAGER: &str = "secretsmanager";
const GET_SECRET_VALUE: &str = "GetSecretValue";
const SYSTEMS_MANAGER: &str = "ssm";
const GET_PARAMETER: &str = "GetParameter";

/// The ONE sentence this interface answers every request it does not serve with. It has no
/// variable part: an extension says that it could not serve the request and leaves WHICH class
/// of failure it was to the header beside it.
pub const UNSERVED_BODY: &str = "an unexpected error occurred while executing request";

/// The header the CLASS of such a failure is named in, which is where a client of an AWS
/// endpoint reads an error class from.
pub const ERROR_TYPE_HEADER: &str = "X-Amzn-Errortype";

/// The media type a served read is answered under: an extension answers the output document of
/// the operation it performed, which is JSON.
const JSON_MEDIA_TYPE: &str = "application/json";

/// The media type the sentence above is answered under, which is text.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The status a served read answers with.
const SERVED_STATUS: u16 = 200;

/// The status this interface refuses a read it will not authenticate with: the caller may not
/// make the call, which is a failure of the request rather than of the environment.
const REFUSED_STATUS: u16 = 400;

/// The status a path this interface serves nothing at answers with, as every other interface of
/// an execution environment answers one ([`super::runtime_api`]).
const NOT_ROUTED_STATUS: u16 = 404;

/// The status a read this interface could not CARRY OUT at all answers with: no service was
/// reached, so the failure is the environment's rather than the caller's.
const NOT_CARRIED_STATUS: u16 = 500;

/// The class a refusal of a caller that may not make the call names: the AWS-common
/// `AccessDeniedException`, which is also the class Secrets Manager names when it refuses a
/// read of a secret the role is not granted.
const ACCESS_DENIED_CLASS: &str = "AccessDeniedException";

/// ONE request addressed at this interface, and what it is served through.
#[derive(Debug)]
pub struct Serving<'a> {
    /// The seam the read is PERFORMED through: the extension calls the service that holds the
    /// value as the invocation's own identity, exactly as the handler's SDK calls it.
    pub access: &'a AwsAccess,
    /// The request as the host was handed it.
    pub request: &'a Requested<'a>,
    /// What the run has left of its deadline, which bounds the read: a read made through this
    /// interface cannot outlast the invocation that made it.
    pub within: Duration,
}

/// What this interface answers `serving`'s request, and [`Reached::Elsewhere`] for a request
/// addressed anywhere else — or made in an environment that runs no such extension, where the
/// address is one nothing inside the sandbox answers.
pub async fn answered(serving: &Serving<'_>) -> Reached {
    let request = serving.request;
    let Some(addressed) = addressed(request.url) else {
        return Reached::Elsewhere;
    };
    // The interface is the EXTENSION's, so it exists exactly where the extension RUNS: in an
    // environment that mounted its layer. A run given no sandbox of this emulator, and one
    // whose environment mounts that layer nowhere, addresses nothing here.
    if !request
        .sandbox
        .is_some_and(|sandbox| runs_the_extension(sandbox.facts()))
    {
        return Reached::Elsewhere;
    }
    // The token is REQUIRED of every read, so it is read before the path is: a caller that
    // cannot show it holds the environment's own token is told nothing about which paths the
    // environment serves.
    if !presents_the_environments_token(request.headers, serving.access.identity()) {
        return Reached::Answered(unserved(REFUSED_STATUS, Some(ACCESS_DENIED_CLASS)));
    }
    let query = query_parameters(&addressed.query);
    match (request.method, addressed.path.as_str()) {
        // A value is READ, so each path takes the method a read is made with.
        ("GET", SECRET_PATH) => {
            read(serving, SECRETS_MANAGER, GET_SECRET_VALUE, &secret_read(&query)).await
        }
        ("GET", PARAMETER_PATH) => {
            read(
                serving,
                SYSTEMS_MANAGER,
                GET_PARAMETER,
                &parameter_read(&query),
            )
            .await
        }
        _ => Reached::Answered(unserved(NOT_ROUTED_STATUS, None)),
    }
}

/// WHERE one URL addresses on this interface: the path it names, and the query it carries.
#[derive(Debug, PartialEq, Eq)]
struct Addressed {
    /// The path, with a trailing separator trimmed off as the other interfaces of an execution
    /// environment trim one ([`super::instance_metadata`]).
    path: String,
    /// The query, as the URL wrote it, and empty for a URL that writes none.
    query: String,
}

/// Read `url` as an address of this interface, or `None` for a URL that addresses something
/// else.
///
/// The address is the SANDBOX's own loopback interface and the port the extension publishes
/// ([`EXTENSION_PORT`]), reached over the scheme it serves ([`EXTENSION_SCHEME`]), read with the
/// `http` crate's URI type — the maintained parser this workspace already reads a request line
/// with — so a value that is no URL addresses nothing and every spelling of the loopback
/// interface names the one interface
/// (`::service_common::data_plane_addressing::names_the_loopback_interface`), which is what a
/// handler writing `localhost` rather than an address literal wrote.
fn addressed(url: &str) -> Option<Addressed> {
    let parsed = ::http::Uri::try_from(url).ok()?;
    if !parsed
        .scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case(EXTENSION_SCHEME))
    {
        return None;
    }
    let authority = parsed.authority().map(::http::uri::Authority::as_str)?;
    if !names_the_loopback_interface(authority) {
        return None;
    }
    if addressed_port(Some(authority)) != Some(EXTENSION_PORT) {
        return None;
    }
    Some(Addressed {
        path: parsed.path().trim_end_matches('/').to_string(),
        query: parsed.query().unwrap_or_default().to_string(),
    })
}

/// Whether the execution environment `facts` describes RUNS this extension: whether a version
/// Lambda publishes the extension as is among the layers that environment mounted
/// ([`crate::state::published_layers::names_the_parameters_and_secrets_extension`]).
fn runs_the_extension(facts: &FunctionFacts) -> bool {
    facts
        .layers
        .iter()
        .any(|arn| crate::state::published_layers::names_the_parameters_and_secrets_extension(arn))
}

/// Whether the read presents the token the ENVIRONMENT exports.
///
/// The token is the session token of the credential the run was given, which is what the
/// environment names `AWS_SESSION_TOKEN` and the only token a handler inside it can read
/// ([`super::credential_variables`], the one place that decides what the run is given). The
/// presented value has to BE that token, so a read presenting no such header, presenting an
/// empty value, or presenting another environment's token is not authenticated.
///
/// An environment that was given no WHOLE credential exports no session token at all: it has
/// nothing for a caller to present and nothing to compare a presented value against, so no read
/// of it is authenticated and none is served. Accepting one would serve a secret to a caller
/// whose credential was never checked.
///
/// Compared as a whole value: the token is the ENVIRONMENT's own, presented by code already
/// running inside that environment, so what this check decides is which environment the caller
/// is in — it guards no value against a caller that could guess at one from outside.
fn presents_the_environments_token(
    headers: &[(String, String)],
    identity: Option<&CallerIdentity>,
) -> bool {
    let Some(presented) = header(headers, TOKEN_HEADER) else {
        return false;
    };
    environment_session_token(identity).is_some_and(|held| presented == held)
}

/// The session token the environment exports, read out of the very list of credential variables
/// the run is given, so the token this interface checks and the token the handler reads cannot
/// drift apart. `None`, and never an empty value, for a run that exports none.
fn environment_session_token(identity: Option<&CallerIdentity>) -> Option<String> {
    super::credential_variables(identity)
        .into_iter()
        .find(|(name, value)| *name == super::SESSION_TOKEN_VARIABLE && !value.is_empty())
        .map(|(_name, value)| value)
}

/// The parameters `query` carries, read by the maintained reader of the form a URL's query is
/// written in (`::form_urlencoded`), so each name and value is decoded as the client that built
/// the URL encoded it.
///
/// The FIRST value of a name written more than once is the one taken, as a reader that fills
/// one value per name does.
fn query_parameters(query: &str) -> BTreeMap<String, String> {
    let mut parameters: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in ::form_urlencoded::parse(query.as_bytes()) {
        parameters
            .entry(name.into_owned())
            .or_insert_with(|| value.into_owned());
    }
    parameters
}

/// The `GetSecretValue` input one read of the secret path makes: each value the query names,
/// under the name that operation's own model gives the member it is
/// (`GetSecretValueRequest$SecretId`, `$VersionId`, `$VersionStage`).
///
/// A member the query does not name is left OUT, so what a read naming only the secret answers
/// is what that operation's own model says it answers rather than something this interface
/// decided for it.
fn secret_read(query: &BTreeMap<String, String>) -> Value {
    let mut input = Map::new();
    for (parameter, member) in [
        (SECRET_ID, "SecretId"),
        (SECRET_VERSION_ID, "VersionId"),
        (SECRET_VERSION_STAGE, "VersionStage"),
    ] {
        if let Some(value) = query.get(parameter) {
            input.insert(member.to_string(), json!(value));
        }
    }
    Value::Object(input)
}

/// The `GetParameter` input one read of the parameter path makes.
///
/// A VERSION or a LABEL of the parameter is named in the NAME itself: "To query by parameter
/// label, use `\"Name\": \"name:label\"`. To query by parameter version, use `\"Name\":
/// \"name:version\"`" (`GetParameterRequest$Name`), so the selector the query carries is
/// written where that operation reads one.
fn parameter_read(query: &BTreeMap<String, String>) -> Value {
    let mut input = Map::new();
    if let Some(name) = query.get(PARAMETER_NAME) {
        let selector = [PARAMETER_VERSION, PARAMETER_LABEL]
            .into_iter()
            .filter_map(|parameter| query.get(parameter))
            .find(|selector| !selector.is_empty());
        let named = match selector {
            Some(selector) => format!("{name}:{selector}"),
            None => name.clone(),
        };
        input.insert("Name".to_string(), json!(named));
    }
    // `WithDecryption` is a boolean (`GetParameterRequest$WithDecryption`), so a query stating
    // neither of its two values states nothing and the member is left out for that operation's
    // own default to answer.
    if let Some(asked) = query
        .get(PARAMETER_WITH_DECRYPTION)
        .and_then(|value| read_boolean(value))
    {
        input.insert("WithDecryption".to_string(), json!(asked));
    }
    Value::Object(input)
}

/// `value` read as the boolean a query writes one as, and `None` for text that is neither of a
/// boolean's two values.
fn read_boolean(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Perform ONE read: `operation` of `service`, carrying `input`, and answer what that service
/// answered.
///
/// The call is made through the seam the handler's OWN calls go through
/// ([`super::aws_api::AwsAccess::call_within`]) and in the Region the invocation was addressed
/// to, so it is signed as the session of the function's execution role and decided by the
/// called service against the policies in force on it. Nothing of the answer is rewritten: a
/// served read carries that operation's own output document, and a refusal carries the status
/// and the class that service named.
async fn read(serving: &Serving<'_>, service: &str, operation: &str, input: &Value) -> Reached {
    let access = serving.access;
    let answered = access
        .call_within(
            service,
            operation,
            access.region(),
            &input.to_string(),
            serving.within,
        )
        .await;
    Reached::Answered(match answered {
        Ok(answer) if (200..300).contains(&answer.status) => served(&answer.body),
        Ok(answer) => unserved(
            answer.status,
            super::aws_api::refusal_class(answer.error_type.as_deref(), &answer.body).as_deref(),
        ),
        // A read this interface could not carry out at all reached no service, so there is no
        // answer of one to report and no class to name.
        Err(_not_made) => unserved(NOT_CARRIED_STATUS, None),
    })
}

/// The answer a SERVED read carries: the output document of the operation the read performed,
/// as the called service answered it.
fn served(document: &str) -> Answered {
    Answered {
        status: SERVED_STATUS,
        headers: vec![(
            "Content-Type".to_string(),
            JSON_MEDIA_TYPE.to_string(),
        )],
        body: document.as_bytes().to_vec(),
    }
}

/// The answer every request this interface does NOT serve carries: `status`, the class `named`
/// where the failure names one, and this interface's one sentence.
fn unserved(status: u16, named: Option<&str>) -> Answered {
    let mut headers = vec![(
        "Content-Type".to_string(),
        TEXT_MEDIA_TYPE.to_string(),
    )];
    if let Some(named) = named {
        headers.push((ERROR_TYPE_HEADER.to_string(), named.to_string()));
    }
    Answered {
        status,
        headers,
        body: UNSERVED_BODY.as_bytes().to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ARN of the published extension layer in a Region, as this emulator advertises it.
    fn extension_layer(region: &str) -> String {
        crate::state::published_layers::PUBLISHED_LAYERS[0].version_arn(region)
    }

    /// One row of the addressing table: the URL a handler wrote, and the path and query it
    /// addresses on this interface — `None` for a URL that addresses something else.
    struct Addressing {
        case: &'static str,
        url: &'static str,
        addressed: Option<(&'static str, &'static str)>,
    }

    /// RULE: the interface is addressed at the sandbox's own loopback interface and the port the
    /// extension publishes, however the handler spelled that interface, and at nothing else.
    ///
    /// The rows differ along what the rule generalises over: the SPELLING of the loopback
    /// interface, the port, and whether the value is an address of this sandbox at all.
    #[test]
    fn the_extension_is_addressed_on_the_sandboxs_loopback_port() {
        let rows: [Addressing; 9] = [
            Addressing {
                case: "localhost by name",
                url: "http://localhost:2773/secretsmanager/get?secretId=x",
                addressed: Some(("/secretsmanager/get", "secretId=x")),
            },
            Addressing {
                case: "the loopback address literal",
                url: "http://127.0.0.1:2773/systemsmanager/parameters/get?name=x",
                addressed: Some(("/systemsmanager/parameters/get", "name=x")),
            },
            Addressing {
                case: "the IPv6 loopback literal",
                url: "http://[::1]:2773/secretsmanager/get",
                addressed: Some(("/secretsmanager/get", "")),
            },
            Addressing {
                case: "a trailing separator on the path",
                url: "http://localhost:2773/secretsmanager/get/",
                addressed: Some(("/secretsmanager/get", "")),
            },
            Addressing {
                case: "another port of the sandbox",
                url: "http://localhost:9001/secretsmanager/get",
                addressed: None,
            },
            Addressing {
                case: "the scheme the extension does not serve",
                url: "https://localhost:2773/secretsmanager/get",
                addressed: None,
            },
            Addressing {
                case: "no port at all",
                url: "http://localhost/secretsmanager/get",
                addressed: None,
            },
            Addressing {
                case: "an address that is not the sandbox's",
                url: "http://secretsmanager.us-east-1.amazonaws.com:2773/secretsmanager/get",
                addressed: None,
            },
            Addressing {
                case: "a value that is no URL",
                url: "not-a-url",
                addressed: None,
            },
        ];
        for Addressing {
            case,
            url,
            addressed: expected,
        } in rows
        {
            let actual = addressed(url);
            let reported = actual
                .as_ref()
                .map(|addressed| (addressed.path.as_str(), addressed.query.as_str()));
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?} for {url:?}, got {reported:?}"
            );
        }
    }

    /// RULE: the interface is served exactly where the extension RUNS — in an environment whose
    /// mounted layers include a version Lambda publishes the extension as — and nowhere else.
    ///
    /// The rows differ along WHICH layers the environment mounted: none, the extension's own
    /// build for each architecture it is published for, another layer of the account, and the
    /// extension beside another layer.
    #[test]
    fn only_an_environment_that_mounts_the_extension_serves_it() {
        let region = "eu-west-1";
        let other = format!("arn:aws:lambda:{region}:000000000000:layer:a-layer-of-the-account:3");
        let arm = crate::state::published_layers::PUBLISHED_LAYERS[1].version_arn(region);
        let rows: [(&str, Vec<String>, bool); 5] = [
            ("an environment that mounts no layer", Vec::new(), false),
            (
                "an environment that mounts the extension",
                vec![extension_layer(region)],
                true,
            ),
            (
                "an environment that mounts its 64-bit Arm build",
                vec![arm],
                true,
            ),
            (
                "an environment that mounts another layer of the account",
                vec![other.clone()],
                false,
            ),
            (
                "an environment that mounts the extension beside another layer",
                vec![other, extension_layer(region)],
                true,
            ),
        ];
        for (case, layers, expected) in rows {
            let facts = FunctionFacts {
                function_name: "probe".to_string(),
                function_version: "$LATEST".to_string(),
                handler: "lambda_function.lambda_handler".to_string(),
                account_id: "000000000000".to_string(),
                region: region.to_string(),
                architecture: "x86_64".to_string(),
                restored_from_a_snapshot: false,
                layers: layers.clone(),
            };
            let actual = runs_the_extension(&facts);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the extension to be run={expected}, got {actual} for \
                 {layers:?}"
            );
        }
    }

    /// RULE: each read carries the value the query named, under the member the called
    /// operation's own model gives it, and names no member the query did not state.
    #[test]
    fn a_read_carries_the_members_the_query_named() {
        let read = |url: &str| {
            query_parameters(
                &addressed(url)
                    .unwrap_or_else(|| panic!("the probe URL addresses the interface: {url}"))
                    .query,
            )
        };
        let secret = secret_read(&read(
            "http://localhost:2773/secretsmanager/get?secretId=arn%3Aaws%3Asecretsmanager%3A\
             us-east-1%3A000000000000%3Asecret%3Aheld-AbCdEf&versionStage=AWSPREVIOUS",
        ));
        assert_eq!(
            secret,
            json!({
                "SecretId": "arn:aws:secretsmanager:us-east-1:000000000000:secret:held-AbCdEf",
                "VersionStage": "AWSPREVIOUS",
            }),
            "case \"a secret read naming a version stage\": expected the decoded identifier and \
             that stage, got {secret}"
        );
        let plain = secret_read(&read("http://localhost:2773/secretsmanager/get?secretId=held"));
        assert_eq!(
            plain,
            json!({"SecretId": "held"}),
            "case \"a secret read naming only the secret\": expected no version member, got \
             {plain}"
        );
        let versioned = parameter_read(&read(
            "http://localhost:2773/systemsmanager/parameters/get?name=%2Fheld%2Fone&version=4\
             &withDecryption=TRUE",
        ));
        assert_eq!(
            versioned,
            json!({"Name": "/held/one:4", "WithDecryption": true}),
            "case \"a parameter read naming a version\": expected the version in the name, got \
             {versioned}"
        );
        let labelled = parameter_read(&read(
            "http://localhost:2773/systemsmanager/parameters/get?name=%2Fheld%2Fone&label=live\
             &withDecryption=neither",
        ));
        assert_eq!(
            labelled,
            json!({"Name": "/held/one:live"}),
            "case \"a parameter read naming a label and no boolean\": expected the label in the \
             name and no decryption member, got {labelled}"
        );
    }

    /// RULE: a read presents the token the environment exports and the presented value has to BE
    /// that token; a read presenting none, presenting another, or made in an environment that
    /// exports no token at all is not authenticated.
    ///
    /// The rows differ along WHAT the read presents against what the environment holds.
    #[test]
    fn a_read_presents_the_environments_own_token() {
        let held = CallerIdentity {
            access_key_id: "ASIAEXECUTIONROLESESSION".to_string(),
            secret_access_key: "a-secret-no-answer-carries".to_string(),
            session_token: "the-environments-own-session-token".to_string(),
        };
        let partial = CallerIdentity {
            session_token: String::new(),
            ..held.clone()
        };
        let presenting = |value: Option<&str>| {
            value.map_or_else(Vec::new, |value| {
                vec![(TOKEN_HEADER.to_string(), value.to_string())]
            })
        };
        let rows: [(&str, Option<&str>, Option<&CallerIdentity>, bool); 6] = [
            (
                "the environment's own token",
                Some("the-environments-own-session-token"),
                Some(&held),
                true,
            ),
            ("another token", Some("not-the-token"), Some(&held), false),
            ("no header at all", None, Some(&held), false),
            ("an empty token", Some(""), Some(&held), false),
            (
                "an environment given no credential",
                Some("anything"),
                None,
                false,
            ),
            (
                "an environment given a credential with no session token",
                Some("anything"),
                Some(&partial),
                false,
            ),
        ];
        for (case, presented, identity, expected) in rows {
            let actual = presents_the_environments_token(&presenting(presented), identity);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the read to be authenticated={expected}, got {actual}"
            );
        }
    }

    /// RULE: a request this interface does not serve carries its one sentence, and names the
    /// class of the failure where there is one.
    #[test]
    fn an_unserved_request_carries_one_sentence() {
        let refused = unserved(REFUSED_STATUS, Some(ACCESS_DENIED_CLASS));
        assert_eq!(
            String::from_utf8_lossy(&refused.body),
            UNSERVED_BODY,
            "case \"a refused read\": expected the interface's one sentence, got {:?}",
            String::from_utf8_lossy(&refused.body)
        );
        assert!(
            refused
                .headers
                .iter()
                .any(|(name, value)| name == ERROR_TYPE_HEADER && value == ACCESS_DENIED_CLASS),
            "case \"a refused read\": expected the class in {ERROR_TYPE_HEADER}, got {:?}",
            refused.headers
        );
        let unrouted = unserved(NOT_ROUTED_STATUS, None);
        assert!(
            !unrouted
                .headers
                .iter()
                .any(|(name, _value)| name == ERROR_TYPE_HEADER),
            "case \"a path the interface serves nothing at\": expected no class to be named, got \
             {:?}",
            unrouted.headers
        );
    }
}
