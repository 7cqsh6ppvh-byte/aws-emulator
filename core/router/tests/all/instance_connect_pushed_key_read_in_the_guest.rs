// SPDX-License-Identifier: CC0-1.0

//! A public key PUSHED at an instance with EC2 Instance Connect, READ BACK from inside that
//! instance's guest, on the whole assembled emulator a client talks to.
//!
//! RULE under test: a push lands the key ON the machine it names, so the instance's own
//! metadata service publishes it to the guest — under the OS user the push named, as the key
//! material the push carried — and a program inside the guest reads it there. The keys a
//! machine publishes are exactly the ones still within their published lifetime: a user the
//! push named has the key that push carried, a later push for the same user replaces the key
//! that user had, a user nothing was pushed for has none, and a machine nothing was pushed at
//! publishes no such category at all.
//!
//! This suite drives the ASSEMBLED router — every service on one engine, as
//! `core/router/src/lib.rs` assembles it — because the behaviour spans four services: the
//! machine and its metadata service are Amazon EC2's, the role the node runs as is IAM's, the
//! push is EC2 Instance Connect's, and the program that reads the key inside the guest is
//! delivered by Systems Manager's Run Command. Every fact is written and read through the
//! service that owns it, and the read itself happens in the guest, as the script's own `curl`
//! of the link-local metadata address. Assembling the whole router costs stack (see
//! `boot_serve.rs`), so it is built — and the requests driven — on a sized thread.
//!
//! Nothing here waits a fixed time: Amazon EC2's move to `running`, the node's registration
//! and the invocation's move off `Pending` are each a stored due instant, so the suite LOOKS
//! AGAIN until the condition holds or [`DEADLINE`] passes, and no assertion is made about
//! elapsed time.
//!
//! The rows span what the rule generalises over: which OS user a key was pushed for, the key
//! material itself (two algorithms, bodies of different lengths), how many pushes a user has
//! had (one, and one replaced by a later one), and a user nothing was pushed for at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, element, elements, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The public Systems Manager parameter a client resolves the Amazon Linux 2023 image id
/// through, which is the image this instance is launched from.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The AWS-managed policy a client attaches to an instance profile's role so the agent in the
/// guest registers the node and takes the commands sent to it.
const SSM_CORE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore";

/// The service principal a role has to admit for Amazon EC2 to act as it on an instance's
/// behalf.
const EC2_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The instance profile and the role this suite's node runs as.
const PROFILE: &str = "instance-connect-guest-read";
const ROLE: &str = "instance-connect-guest-read-role";

/// The document Run Command runs a shell script on a Linux node with.
const SHELL_DOCUMENT: &str = "AWS-RunShellScript";

/// The instance state a client's `instance_running` waiter waits for.
const RUNNING: &str = "running";

/// The `PingStatus` of a node whose agent is responding.
const ONLINE: &str = "Online";

/// The invocation status a served script ends in.
const SUCCESS_STATUS: &str = "Success";

/// The statuses an invocation has reached its end in
/// (`smithy_query(query="shape",shape="CommandInvocationStatus")`).
const TERMINAL_STATUSES: &[&str] = &["Success", "Cancelled", "TimedOut", "Failed"];

/// The link-local address an instance's metadata service answers its own guest at, and the
/// category the keys pushed at the instance are published under.
const METADATA_ADDRESS: &str = "http://169.254.169.254";
const ACTIVE_KEYS_CATEGORY: &str = "/latest/meta-data/managed-ssh-keys/active-keys";

/// The category the metadata service LISTS the pushed keys under, as its listing of every
/// category names it.
const MANAGED_SSH_KEYS_SEGMENT: &str = "managed-ssh-keys";

/// How long a case is given for a condition another component's clock owes.
///
/// Generous on purpose: each span is a stored due instant and nothing sleeps for one, so a
/// case looks again until the condition holds. All this bound is for is that a move that never
/// comes fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before polling again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and where its Region comes from; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One answer, reduced to what a client branches on.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The body as the service wrote it, which is what an XML wire is read from.
    text: String,
    /// The same body parsed, for a JSON wire.
    body: Value,
}

/// One request this suite sends: where it goes, and what it carries.
struct Call<'a> {
    /// The signing name whose endpoint it is sent to, which is what routes it.
    signing_name: &'a str,
    content_type: &'a str,
    /// `x-amz-target`, for the RPC wires that carry the operation in a header.
    target: Option<String>,
    body: String,
}

/// One `POST /` at `call.signing_name`'s endpoint in [`REGION`].
fn send(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, call: Call<'_>) -> Answer {
    let Call {
        signing_name,
        content_type,
        target,
        body,
    } = call;
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer { status, text, body }
}

/// One form-encoded action at `signing_name`'s endpoint — the ec2Query and awsQuery wires.
fn form_call<'a>(
    signing_name: &'a str,
    version: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> Call<'a> {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    Call {
        signing_name,
        content_type: "application/x-www-form-urlencoded",
        target: None,
        body,
    }
}

/// One ec2Query action of Amazon EC2 that must be served, as its XML body.
fn ec2_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) -> String {
    let answer = send(
        router,
        runtime,
        form_call("ec2", EC2_API_VERSION, action, parameters),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got {answer:?}"
    );
    answer.text
}

/// One awsQuery action of IAM that must be served.
fn iam_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(&str, &str)],
) {
    let answer = send(
        router,
        runtime,
        form_call("iam", IAM_API_VERSION, action, parameters),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: IAM {action} must be served, got {answer:?}"
    );
}

/// One Systems Manager operation over its awsJson1_1 wire that must be served.
fn ssm_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let answer = send(
        router,
        runtime,
        Call {
            signing_name: "ssm",
            content_type: "application/x-amz-json-1.1",
            target: Some(format!("AmazonSSM.{operation}")),
            body: body.to_string(),
        },
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: Systems Manager {operation} must be served, got {answer:?}"
    );
    answer.body
}

/// One EC2 Instance Connect push over its awsJson1_1 wire that must be served.
fn pushed(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    instance_id: &str,
    os_user: &str,
    public_key: &str,
) {
    let answer = send(
        router,
        runtime,
        Call {
            signing_name: "ec2-instance-connect",
            content_type: "application/x-amz-json-1.1",
            target: Some("AWSEC2InstanceConnectService.SendSSHPublicKey".to_string()),
            body: json!({
                "InstanceId": instance_id,
                "InstanceOSUser": os_user,
                "SSHPublicKey": public_key,
            })
            .to_string(),
        },
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: SendSSHPublicKey must be served, got {answer:?}"
    );
    assert_eq!(
        answer.body["Success"].as_bool(),
        Some(true),
        "case {case:?}: SendSSHPublicKey must report the push served, got {answer:?}"
    );
}

/// A trust policy admitting `principal` and nothing else, written with none of `&`, `=`, `+`
/// or `%` in it.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// Build the instance profile the node runs as, the way a client builds one, so the agent in
/// its guest registers the node and takes the commands sent to it.
fn create_profile(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) {
    let trust = trust_policy(EC2_PRINCIPAL);
    iam_ok(
        router,
        runtime,
        PROFILE,
        "CreateRole",
        &[("RoleName", ROLE), ("AssumeRolePolicyDocument", &trust)],
    );
    iam_ok(
        router,
        runtime,
        PROFILE,
        "AttachRolePolicy",
        &[("RoleName", ROLE), ("PolicyArn", SSM_CORE_POLICY)],
    );
    iam_ok(
        router,
        runtime,
        PROFILE,
        "CreateInstanceProfile",
        &[("InstanceProfileName", PROFILE)],
    );
    iam_ok(
        router,
        runtime,
        PROFILE,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", PROFILE), ("RoleName", ROLE)],
    );
}

/// The image id the public Systems Manager parameter resolves to.
fn image_id(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> String {
    let answered = ssm_ok(
        router,
        runtime,
        "the image",
        "GetParameter",
        &json!({ "Name": AL2023_PARAMETER }),
    );
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("GetParameter must report an image id, got {answered}"))
        .to_string()
}

/// Launch one instance running as this suite's profile, as the id Amazon EC2 answered with.
fn launch(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, image: &str) -> String {
    let launched = ec2_ok(
        router,
        runtime,
        "the node",
        "RunInstances",
        &[
            ("ImageId", image),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("IamInstanceProfile.Name", PROFILE),
        ],
    );
    element(&launched, "instanceId")
}

/// Look again until Amazon EC2 reports `instance_id` running — the condition a client's
/// `instance_running` waiter waits for — and then until Systems Manager reports it as a
/// managed node whose agent is responding.
fn when_managed(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    instance_id: &str,
) {
    let until = Instant::now() + DEADLINE;
    loop {
        let described = ec2_ok(
            router,
            runtime,
            case,
            "DescribeInstances",
            &[("InstanceId.1", instance_id)],
        );
        let state = block_of(&described, "instanceState").unwrap_or_default();
        if elements(state, "name").iter().any(|name| name == RUNNING) {
            break;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected Amazon EC2 to report {instance_id} {RUNNING}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
    loop {
        let reported = ssm_ok(
            router,
            runtime,
            case,
            "DescribeInstanceInformation",
            &json!({ "Filters": [{ "Key": "InstanceIds", "Values": [instance_id] }] }),
        );
        let online = reported["InstanceInformationList"]
            .as_array()
            .is_some_and(|listed| {
                listed
                    .iter()
                    .any(|node| node["PingStatus"].as_str() == Some(ONLINE))
            });
        if online {
            break;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected {instance_id} to become a managed node reporting {ONLINE}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Send `commands` to the guest of `instance_id` as one shell script and look again until the
/// invocation has reached a terminal status — answering what that invocation reports, which is
/// what a client reads the script's output and its exit code out of.
fn ran_in_guest(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    instance_id: &str,
    commands: &[String],
) -> Value {
    let sent = ssm_ok(
        router,
        runtime,
        case,
        "SendCommand",
        &json!({
            "DocumentName": SHELL_DOCUMENT,
            "InstanceIds": [instance_id],
            "Parameters": { "commands": commands },
        }),
    );
    let command_id = sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: SendCommand must mint a command id, got {sent}"))
        .to_string();
    let until = Instant::now() + DEADLINE;
    loop {
        let reported = ssm_ok(
            router,
            runtime,
            case,
            "GetCommandInvocation",
            &json!({ "CommandId": command_id, "InstanceId": instance_id }),
        );
        if reported["Status"]
            .as_str()
            .is_some_and(|status| TERMINAL_STATUSES.contains(&status))
        {
            return reported;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the invocation of {command_id} to reach a terminal status, \
             last read {reported}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Key material of the modelled `SSHPublicKey` length (80..4096) whose body is `body_length`
/// base64 characters long, carrying `tag` so the key one push supplied tells itself from every
/// other.
///
/// The algorithm name and the base64 body are what an `authorized_keys` line carries, which is
/// the form a pushed key takes.
fn ssh_key(algorithm: &str, tag: &str, body_length: usize) -> String {
    let filler = "A".repeat(body_length.saturating_sub(tag.len()));
    format!("{algorithm} {filler}{tag}")
}

/// The line the probe script writes for one user, as the script writes it: the category's
/// answer for that user on one line, so a user with none writes an empty value.
fn published_line(os_user: &str, published: &str) -> String {
    format!("KEYS:{os_user}:{published}")
}

/// What the script wrote on standard output.
fn written(report: &Value) -> String {
    report["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The value the script wrote for `os_user`, or `None` when it wrote no line for that user.
fn published_for(output: &str, os_user: &str) -> Option<String> {
    let prefix = published_line(os_user, "");
    output
        .lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .map(str::to_string)
}

/// The script that reads the machine's own metadata service for each of `os_users` and writes
/// one line per user, after one line naming the categories that machine publishes — the
/// in-guest reads an authorized-keys command makes.
///
/// It takes an IMDSv2 session token first and presents it on every read, which is what a
/// program of a guest whose instance requires one has to do.
fn probe_script(os_users: &[&str]) -> Vec<String> {
    let mut lines = vec![
        format!(
            "TOKEN=$(curl -s -X PUT {METADATA_ADDRESS}/latest/api/token \
             -H 'X-aws-ec2-metadata-token-ttl-seconds: 21600')"
        ),
        format!(
            "CATEGORIES=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
             {METADATA_ADDRESS}/latest/meta-data/)"
        ),
        // Unquoted, so the listing's own lines come out as one line of words.
        "echo CATEGORIES:$CATEGORIES".to_string(),
    ];
    for os_user in os_users {
        lines.push(format!(
            "FOUND=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
             {METADATA_ADDRESS}{ACTIVE_KEYS_CATEGORY}/{os_user})"
        ));
        lines.push(format!("echo \"{}$FOUND\"", published_line(os_user, "")));
    }
    lines
}

/// The categories that machine publishes, as the script wrote them: the words of the line it
/// wrote the listing on, up to the first per-user line.
fn categories(output: &str) -> Vec<String> {
    output
        .lines()
        .skip_while(|line| !line.starts_with("CATEGORIES:"))
        .take_while(|line| !line.starts_with("KEYS:"))
        .flat_map(|line| line.trim_start_matches("CATEGORIES:").split_whitespace())
        .map(str::to_string)
        .collect()
}

/// One row: the OS user whose published keys are read, and the key material the machine owes
/// that user once every push has been served.
struct Row {
    case: &'static str,
    os_user: &'static str,
    published: String,
}

#[test]
fn a_pushed_key_is_read_from_inside_the_guest_through_the_instances_metadata_service() {
    std::thread::Builder::new()
        .name("instance-connect-guest-read".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            // Signatures are not what this suite is about; the router still reads the SigV4
            // credential scope, which is where each call's Region comes from.
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            create_profile(&router, &runtime);
            let image = image_id(&router, &runtime);
            let instance_id = launch(&router, &runtime, &image);
            when_managed(&router, &runtime, "the node", &instance_id);

            // Nothing has been pushed at the machine yet, so its metadata service publishes
            // no key for any user — the category is not there at all.
            let before = ran_in_guest(
                &router,
                &runtime,
                "before any push",
                &instance_id,
                &probe_script(&["ec2-user"]),
            );
            assert_eq!(
                before["Status"].as_str(),
                Some(SUCCESS_STATUS),
                "before any push: the probe script must be served, got {before}"
            );
            let before = written(&before);
            assert!(
                !categories(&before).iter().any(|category| category == MANAGED_SSH_KEYS_SEGMENT),
                "before any push: a machine nothing was pushed at must publish no such \
                 category, got {before:?}"
            );
            assert_eq!(
                published_for(&before, "ec2-user").as_deref(),
                Some(""),
                "before any push: a machine nothing was pushed at must publish no key, got \
                 {before:?}"
            );

            // The pushes: two algorithms, bodies of different lengths, two users, and one user
            // pushed twice so the later push is what that user then has.
            let first = ssh_key("ssh-ed25519", "EDFIRST", 68);
            let replaced = ssh_key("ssh-ed25519", "EDSECOND", 68);
            let other = ssh_key("ssh-rsa", "RSAKEY", 372);
            for (os_user, public_key) in [
                ("ec2-user", &first),
                ("ec2-user", &replaced),
                ("appuser", &other),
            ] {
                pushed(
                    &router,
                    &runtime,
                    "the pushes",
                    &instance_id,
                    os_user,
                    public_key,
                );
            }

            // ONE script, reading the machine's own metadata service for each user — the read
            // a program inside the guest makes.
            let probed = ran_in_guest(
                &router,
                &runtime,
                "the in-guest read",
                &instance_id,
                &probe_script(&["ec2-user", "appuser", "nobody"]),
            );
            assert_eq!(
                probed["Status"].as_str(),
                Some(SUCCESS_STATUS),
                "the in-guest read must be served, got {probed}"
            );
            let output = written(&probed);
            assert!(
                categories(&output).iter().any(|category| category == MANAGED_SSH_KEYS_SEGMENT),
                "a machine with a key pushed at it must publish the category, got {output:?}"
            );

            let rows = [
                Row {
                    case: "the user pushed twice has the key of its later push",
                    os_user: "ec2-user",
                    published: replaced.clone(),
                },
                Row {
                    case: "the other user has its own key",
                    os_user: "appuser",
                    published: other.clone(),
                },
                Row {
                    case: "a user nothing was pushed for has none",
                    os_user: "nobody",
                    published: String::new(),
                },
            ];
            for row in &rows {
                let read = published_for(&output, row.os_user).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the script must write a line for {os_user}, got \
                         {output:?}",
                        case = row.case,
                        os_user = row.os_user
                    )
                });
                assert_eq!(
                    read, row.published,
                    "case {case:?}: expected {os_user} to publish {expected:?}, got {read:?}",
                    case = row.case,
                    os_user = row.os_user,
                    expected = row.published
                );
            }
            // The key the FIRST push carried is no longer what that user has: a push for a
            // user replaces that user's key rather than adding one more.
            assert!(
                !output.contains("EDFIRST"),
                "a replaced key must no longer be published, got {output:?}"
            );
        })
        .expect("the sized thread spawns")
        .join()
        .expect("the suite's thread completes");
}
