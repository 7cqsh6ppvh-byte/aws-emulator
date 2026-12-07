// SPDX-License-Identifier: CC0-1.0

//! What a managed node's guest may WRITE, decided by the composite `aws:userid` of the session
//! its instance profile gives it — and what its script reads back about a write that was
//! refused, with Systems Manager, Amazon EC2, IAM, AWS STS and Amazon S3 on one engine
//! ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test, in two halves:
//!
//! * A guest's calls are made as the assumed-role session the service that owns instances mints
//!   for the machine, named for the INSTANCE, so `aws:userid` for them is the `<role id>`,
//!   a colon and that instance's id (`GetCallerIdentity` "returns details about the IAM user or
//!   role whose credentials are used to call the operation", and the values it answers are
//!   "those listed in the aws:userid column in the Principal table"). A statement conditioned
//!   on that composite therefore admits exactly the instance it names: a document carrying one
//!   statement for the launched instance and its twin for another instance id gives OPPOSITE
//!   verdicts on the two prefixes they cover, which is how a client pins a permission to one
//!   machine.
//! * The REDIRECTIONS of the command that made the refused call take effect in the order they
//!   were written ("the redirections shall be processed in the order they appear"), so the
//!   service's own refusal reaches the script however it collects its command's diagnostics —
//!   merged into the capture, captured while the output is thrown away (`2>&1 > /dev/null`, the
//!   form a probe asking for the diagnostics ALONE is written as), or put in a file of the
//!   machine's own storage.
//!
//! Why a client cares: an in-guest script is the only observation point inside a machine, and
//! the whole point of an instance profile is that what a machine may do follows the identity it
//! runs as. A guest whose capture of a refusal comes back EMPTY leaves the script unable to say
//! whether its call was refused, why, or whether it was made at all — and a policy written to
//! admit one instance cannot be told to work.
//!
//! The rows differ along what the rule generalises over: the FORM the script collects the
//! refused command's diagnostics with. The identity half is its own case, over the two prefixes
//! the twin statements cover.

use std::collections::BTreeMap;

use serde_json::Value;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN, SSM_CORE_POLICY_ARN,
};
use super::guest_instance_profile_identity::{online, settled_invocation};

/// The bucket both statements of the document cover one prefix of.
const BUCKET: &str = "userid-scoped-writes";

/// The role the node runs as, and the instance profile carrying it.
const ROLE: &str = "userid-scoped-role";
const PROFILE: &str = "userid-scoped-profile";

/// The prefix the statement conditioned on the LAUNCHED instance's composite covers, and the
/// one its twin — conditioned on another instance id — covers.
const ALLOWED_KEY: &str = "allowed/report";
const DECOY_KEY: &str = "decoy/report";

/// The instance id the twin statement names, which is no instance of this account at all: the
/// decoy whose permission the launched machine must not inherit.
const DECOY_INSTANCE: &str = "i-0decoy0decoy0deco";

/// The status the AWS CLI answers when the service refused its request ("254 -- The command was
/// successfully parsed and a request was made to the specified service but the service returned
/// an error", AWS CLI return codes), and the one it answers for a call it made.
const SERVICE_REFUSED: &str = "254";
const CALL_MADE: &str = "0";

/// The code Amazon S3 answers a call its authorization refuses with ("AccessDenied — Access
/// Denied", Amazon S3 "Error responses").
const ACCESS_DENIED: &str = "AccessDenied";

/// The trust policy the role of an instance profile carries ("the IAM role … must trust the
/// Amazon EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// One row: how the script collects the diagnostics of the command whose call was refused, and
/// the name it reports what it collected under.
struct Collected {
    case: &'static str,
    name: &'static str,
    /// The lines the script runs for it, with `{name}` and `{put}` still to fill in.
    lines: &'static [&'static str],
}

/// The forms a script collects a refused command's diagnostics with — the axis the rule
/// generalises over.
const ROWS: &[Collected] = &[
    Collected {
        case: "the diagnostics merged into the capture, which is how a script takes both",
        name: "merged",
        lines: &["{name}=$({put} 2>&1)", "echo \"{name}-rc=[$?]\""],
    },
    Collected {
        case: "the diagnostics ALONE, with the command's own output thrown away",
        name: "alone",
        lines: &["{name}=$({put} 2>&1 >/dev/null)", "echo \"{name}-rc=[$?]\""],
    },
    Collected {
        case: "the same, with the descriptor of standard output spelled out",
        name: "spelled",
        lines: &["{name}=$({put} 2>&1 1>/dev/null)", "echo \"{name}-rc=[$?]\""],
    },
    Collected {
        case: "the diagnostics put in a file of the machine's own storage",
        name: "filed",
        lines: &[
            "{put} 2>/tmp/{name}.err",
            "echo \"{name}-rc=[$?]\"",
            "{name}=$(cat /tmp/{name}.err)",
        ],
    },
    Collected {
        case: "both streams in one file, read back as one",
        name: "together",
        lines: &[
            "{put} >/tmp/{name}.out 2>&1",
            "echo \"{name}-rc=[$?]\"",
            "{name}=$(cat /tmp/{name}.out)",
        ],
    },
];

/// The document a client writes to pin one prefix to the LAUNCHED machine and its twin prefix to
/// another instance id: two statements that differ only in the composite their condition names.
fn twin_statements(role_id: &str, instance_id: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[\
         {{\"Effect\":\"Allow\",\"Action\":\"s3:PutObject\",\
         \"Resource\":\"arn:aws:s3:::{BUCKET}/allowed/*\",\
         \"Condition\":{{\"StringEquals\":{{\"aws:userid\":\"{role_id}:{instance_id}\"}}}}}},\
         {{\"Effect\":\"Allow\",\"Action\":\"s3:PutObject\",\
         \"Resource\":\"arn:aws:s3:::{BUCKET}/decoy/*\",\
         \"Condition\":{{\"StringEquals\":{{\"aws:userid\":\"{role_id}:{DECOY_INSTANCE}\"}}}}}}]}}"
    )
}

/// The session ARN AWS reports for the calls an instance makes with its instance profile: a
/// session of the profile's role, named for the instance.
fn session_arn(instance_id: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{ROLE}/{instance_id}",
        engine::emulator_account_id()
    )
}

/// Create the bucket, the role carrying the twin-statement document, and the instance profile
/// the launch runs as — and answer the role's own unique id, which the composite is built from.
///
/// The document is written AFTER the launch, because the composite it is conditioned on carries
/// the id of the instance that was launched; a policy a client writes takes effect on the next
/// request either way.
async fn bucket_and_profile(emulator: &Emulator, case: &str) -> String {
    let location = "<CreateBucketConfiguration \
                    xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
                    <LocationConstraint>us-west-2</LocationConstraint>\
                    </CreateBucketConfiguration>";
    let (status, body) = emulator
        .s3("PUT", &format!("/{BUCKET}"), location, "application/xml")
        .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: CreateBucket must be served, got {status}: {body}"
    );
    emulator
        .iam(
            case,
            "CreateRole",
            &[
                ("RoleName", ROLE),
                ("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
            ],
        )
        .await;
    emulator
        .iam(
            case,
            "AttachRolePolicy",
            &[("RoleName", ROLE), ("PolicyArn", SSM_CORE_POLICY_ARN)],
        )
        .await;
    emulator
        .iam(
            case,
            "CreateInstanceProfile",
            &[("InstanceProfileName", PROFILE)],
        )
        .await;
    emulator
        .iam(
            case,
            "AddRoleToInstanceProfile",
            &[("InstanceProfileName", PROFILE), ("RoleName", ROLE)],
        )
        .await;
    let reported = emulator.iam(case, "GetRole", &[("RoleName", ROLE)]).await;
    Emulator::answered(&reported, "RoleId")
        .unwrap_or_else(|| panic!("case {case:?}: GetRole must report the role's id: {reported}"))
}

/// The `name=[value]` lines a script reported, as a map from the name to the value.
fn reported(written: &str) -> BTreeMap<String, String> {
    written
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once("=[")?;
            let value = rest.strip_suffix(']')?;
            Some((name.to_string(), value.to_string()))
        })
        .collect()
}

/// RULE, both halves: the guest reports the composite `aws:userid` of its own session, the twin
/// statements admit the prefix conditioned on THAT composite and refuse the one conditioned on
/// another instance id, and the refusal's own words reach the script in every form it collects
/// its command's diagnostics with.
#[tokio::test]
async fn a_guest_reads_the_refusal_of_a_write_outside_its_own_user_id() {
    let case = "a node whose role admits one instance id per prefix";
    let emulator = Emulator::new();
    let role_id = bucket_and_profile(&emulator, case).await;
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let instance = emulator.launch(case, &image, Some(PROFILE)).await;
    let document = twin_statements(&role_id, &instance);
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", ROLE),
                ("PolicyName", "userid-scoped-writes"),
                ("PolicyDocument", &document),
            ],
        )
        .await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;

    // The script: what the machine says it is, the write its own composite admits, and the
    // write its twin's composite does not — collected in each of the forms above.
    let refused = format!("aws s3api put-object --bucket {BUCKET} --key {DECOY_KEY}");
    let mut commands = vec![
        "echo \"userid=[$(aws sts get-caller-identity --query UserId --output text)]\"".to_string(),
        "echo \"arn=[$(aws sts get-caller-identity --query Arn --output text)]\"".to_string(),
        format!(
            "aws s3api put-object --bucket {BUCKET} --key {ALLOWED_KEY} >/dev/null 2>&1\n\
             echo \"allowed-rc=[$?]\""
        ),
    ];
    for row in ROWS {
        for line in row.lines {
            commands.push(line.replace("{name}", row.name).replace("{put}", &refused));
        }
        commands.push(format!("echo \"{}=[${}]\"", row.name, row.name));
    }
    let invocation: Value = settled_invocation(&emulator, case, &instance, &commands).await;
    let written = invocation["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let said = reported(&written);
    let value = |name: &str| said.get(name).cloned().unwrap_or_default();

    // The identity the machine's calls are made as: the role's own id, a colon and the id of
    // the instance the credentials were issued to — the composite a condition names.
    assert_eq!(
        value("userid"),
        format!("{role_id}:{instance}"),
        "case {case:?}: expected the <role id>:<instance id> composite, got {:?} (whole \
         report {written:?})",
        value("userid")
    );
    assert_eq!(
        value("arn"),
        session_arn(&instance),
        "case {case:?}: expected the session of the node's own role, got {:?}",
        value("arn")
    );

    // The prefix conditioned on that composite is the machine's to write, and the object is
    // there afterwards — read back through the service that holds it.
    assert_eq!(
        value("allowed-rc"),
        CALL_MADE,
        "case {case:?}: expected the write its own composite admits to be made, got {:?} \
         (whole report {written:?})",
        value("allowed-rc")
    );
    let (status, length, _) = emulator.s3_head(&format!("/{BUCKET}/{ALLOWED_KEY}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the object the guest wrote at {ALLOWED_KEY} to be there, got \
         {status} (content length {length:?})"
    );

    // ... and the twin prefix, conditioned on another instance id, is refused it — in every
    // form the script collects what the command said with.
    let merged = value(ROWS[0].name);
    for row in ROWS {
        let collected = value(row.name);
        assert_eq!(
            value(&format!("{}-rc", row.name)),
            SERVICE_REFUSED,
            "case {:?}: expected the refused write to answer the status of a service error, \
             got {:?} (whole report {written:?})",
            row.case,
            value(&format!("{}-rc", row.name))
        );
        for named in [
            ACCESS_DENIED,
            "PutObject",
            &session_arn(&instance),
            "s3:PutObject",
            &format!("arn:aws:s3:::{BUCKET}/{DECOY_KEY}"),
        ] {
            assert!(
                collected.contains(named),
                "case {:?}: expected what the script collected to name {named:?}, got \
                 {collected:?}",
                row.case
            );
        }
        assert_eq!(
            collected, merged,
            "case {:?}: expected the same refusal however it is collected, got {collected:?} \
             against {merged:?}",
            row.case
        );
    }

    // And the write that refusal was for landed nothing.
    let (status, length, _) = emulator.s3_head(&format!("/{BUCKET}/{DECOY_KEY}")).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected no object at {DECOY_KEY}, the write the twin statement \
         withheld, got {status} (content length {length:?})"
    );
}
