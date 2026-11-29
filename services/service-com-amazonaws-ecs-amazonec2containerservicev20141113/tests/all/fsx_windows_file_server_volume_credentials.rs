// SPDX-License-Identifier: CC0-1.0

//! What a REGISTRATION's FSx for Windows File Server volume may name as its authorization
//! credential, driven end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! THE RULE UNDER TEST: `FSxWindowsFileServerAuthorizationConfig$credentialsParameter` is
//! "the authorization credential option to use. The authorization credential options can be
//! provided using either the Amazon Resource Name (ARN) of an Secrets Manager secret or SSM
//! Parameter Store parameter" — so the member holds an ARN whose PROVIDER is one of those two
//! credential stores. A registration naming anything else is refused HTTP 400
//! `ClientException` before any revision is written: a value that is not an ARN at all earns
//! the ARN parser's own sentence with the offending value quoted back, and an ARN of any other
//! provider earns the unsupported-provider sentence. A refused registration starts no family
//! and consumes no revision.
//!
//! The table spans what the rule generalises over: which of the two supported providers the
//! ARN names, the partition it is written in, whether its Region field is filled, the form a
//! value that is not an ARN takes (hierarchical name, flat name, nothing at all), which other
//! provider an ARN belongs to, and which volume of the list carries the offending value.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, refusal, service, ACCOUNT};

/// The image every container below starts from: a reference naming a registry this emulator
/// answers nothing for, so the image fetch decides nothing here.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The modelled error class every one of these refusals carries
/// (`smithy_query(query="operation",operation="RegisterTaskDefinition")` -> errors:
/// `ClientException` 400).
const CLIENT_EXCEPTION: &str = "ClientException";

/// The ARN parser's sentence for a value that is not an ARN: its fixed text, with the value
/// the request carried quoted after it.
fn not_an_arn(value: &str) -> String {
    format!("ARNs must start with 'arn:': {value}")
}

/// The sentence an ARN of any provider other than the two credential stores earns — fixed
/// text, carrying nothing from the request.
const UNSUPPORTED_PROVIDER: &str =
    "The credentialsParameter ARN has an unsupported provider. It should either be a Systems \
     Manager ARN or a Secrets Manager ARN.";

/// The Parameter Store parameter holding the file system's credentials, by ARN.
fn parameter_arn() -> String {
    format!("arn:aws:ssm:us-west-2:{ACCOUNT}:parameter/fsx/windows-credentials")
}

/// One FSx for Windows File Server volume whose authorization configuration names
/// `credentials_parameter`.
fn fsx_volume(name: &str, credentials_parameter: &str) -> Value {
    json!({
        "name": name,
        "fsxWindowsFileServerVolumeConfiguration": {
            "fileSystemId": "fs-0123456789abcdef0",
            "rootDirectory": "\\share",
            "authorizationConfig": {
                "credentialsParameter": credentials_parameter,
                "domain": "corp.example.com",
            },
        },
    })
}

/// The one container every registration below declares.
fn containers() -> Value {
    json!([{ "name": "app", "image": IMAGE, "memory": 128 }])
}

/// One row of the table below: the volumes a registration declares, and the message its
/// refusal carries — `None` for a registration that is served.
struct Row {
    case: &'static str,
    volumes: Vec<Value>,
    refused_with: Option<String>,
}

#[tokio::test]
async fn an_fsx_volume_credential_must_be_an_arn_of_a_supported_credential_store() {
    let rows: Vec<Row> = vec![
        Row {
            case: "a Parameter Store parameter's ARN",
            volumes: vec![fsx_volume("share", &parameter_arn())],
            refused_with: None,
        },
        Row {
            case: "a Secrets Manager secret's ARN",
            volumes: vec![fsx_volume(
                "share",
                &format!("arn:aws:secretsmanager:us-west-2:{ACCOUNT}:secret:fsx-AbCdEf"),
            )],
            refused_with: None,
        },
        Row {
            case: "a Parameter Store ARN of another partition",
            volumes: vec![fsx_volume(
                "share",
                &format!("arn:aws-us-gov:ssm:us-gov-west-1:{ACCOUNT}:parameter/fsx/creds"),
            )],
            refused_with: None,
        },
        Row {
            case: "a Parameter Store ARN whose Region field is empty",
            volumes: vec![fsx_volume(
                "share",
                &format!("arn:aws:ssm::{ACCOUNT}:parameter/fsx/creds"),
            )],
            refused_with: None,
        },
        Row {
            case: "the parameter's bare hierarchical name",
            volumes: vec![fsx_volume("share", "/fsx/windows-credentials")],
            refused_with: Some(not_an_arn("/fsx/windows-credentials")),
        },
        Row {
            case: "the parameter's bare flat name",
            volumes: vec![fsx_volume("share", "fsxWindowsCredentials")],
            refused_with: Some(not_an_arn("fsxWindowsCredentials")),
        },
        Row {
            case: "no credential value at all",
            volumes: vec![fsx_volume("share", "")],
            refused_with: Some(not_an_arn("")),
        },
        Row {
            case: "an Amazon SQS queue's ARN",
            volumes: vec![fsx_volume(
                "share",
                &format!("arn:aws:sqs:us-west-2:{ACCOUNT}:fsx-credentials"),
            )],
            refused_with: Some(UNSUPPORTED_PROVIDER.to_string()),
        },
        Row {
            case: "an IAM role's ARN",
            volumes: vec![fsx_volume("share", &format!("arn:aws:iam::{ACCOUNT}:role/fsx"))],
            refused_with: Some(UNSUPPORTED_PROVIDER.to_string()),
        },
        Row {
            case: "an Amazon S3 object's ARN",
            volumes: vec![fsx_volume("share", "arn:aws:s3:::credentials/fsx.txt")],
            refused_with: Some(UNSUPPORTED_PROVIDER.to_string()),
        },
        Row {
            case: "a value carrying the prefix and nothing else an ARN needs",
            volumes: vec![fsx_volume("share", "arn:aws:ssm")],
            refused_with: Some(UNSUPPORTED_PROVIDER.to_string()),
        },
        Row {
            case: "the SECOND volume of the list carries the bare name",
            volumes: vec![
                fsx_volume("first", &parameter_arn()),
                fsx_volume("second", "/fsx/windows-credentials"),
            ],
            refused_with: Some(not_an_arn("/fsx/windows-credentials")),
        },
        Row {
            case: "an FSx volume beside a volume configuring no file system",
            volumes: vec![
                json!({ "name": "scratch", "host": {} }),
                fsx_volume("share", &parameter_arn()),
            ],
            refused_with: None,
        },
        Row {
            case: "a volume configuring no file system at all",
            volumes: vec![json!({ "name": "scratch", "host": {} })],
            refused_with: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // A fresh engine per row, so one row's revisions cannot leak into another.
        let router = service();
        let case = row.case;
        let family = format!("fsx-credentials-{index}");
        let request = json!({
            "family": family,
            "containerDefinitions": containers(),
            "volumes": row.volumes,
        });

        match &row.refused_with {
            None => {
                let answered = ok(&router, "RegisterTaskDefinition", request, case).await;
                assert_eq!(
                    answered["taskDefinition"]["revision"],
                    json!(1),
                    "case {case:?}: the first accepted registration of a family is revision \
                     1, got {answered}"
                );
            }
            Some(message) => {
                let (code, reported) =
                    refusal(&router, "RegisterTaskDefinition", request, case).await;
                assert_eq!(
                    (code.as_str(), reported.as_str()),
                    (CLIENT_EXCEPTION, message.as_str()),
                    "case {case:?}: expected a {CLIENT_EXCEPTION} stating the rule, got \
                     {code:?} with {reported:?}"
                );
                assert_no_family(&router, &family, case).await;
                // The refusal consumed no revision of the family either: the next accepted
                // registration of it is still revision 1.
                let accepted = ok(
                    &router,
                    "RegisterTaskDefinition",
                    json!({
                        "family": family,
                        "containerDefinitions": containers(),
                    }),
                    case,
                )
                .await;
                assert_eq!(
                    accepted["taskDefinition"]["revision"],
                    json!(1),
                    "case {case:?}: a refused registration must consume no revision, got \
                     {accepted}"
                );
            }
        }
    }
}

/// That the account holds no revision of `family` and no family of that name at all — what a
/// refused registration leaves behind.
async fn assert_no_family(router: &MultiServiceRouter, family: &str, case: &str) {
    let revisions = ok(
        router,
        "ListTaskDefinitions",
        json!({ "familyPrefix": family }),
        case,
    )
    .await;
    assert!(
        list(&revisions, "taskDefinitionArns", case).is_empty(),
        "case {case:?}: a refused registration stores no revision, got {revisions}"
    );
    // `status: ALL` lists the families of inactive revisions too, so nothing of the family
    // can hide behind it.
    let families = ok(
        router,
        "ListTaskDefinitionFamilies",
        json!({ "familyPrefix": family, "status": "ALL" }),
        case,
    )
    .await;
    assert!(
        list(&families, "families", case).is_empty(),
        "case {case:?}: a refused registration starts no family, got {families}"
    );
}

/// The round trip: a credential of a supported store is stored with the volume, so a describe
/// reports the ARN the registration was given, and the family lists exactly its one revision.
#[tokio::test]
async fn an_accepted_fsx_volume_reads_back_with_the_credential_it_named() {
    let router = service();
    let case = "a Parameter Store parameter's ARN";
    let family = "fsx-credentials-roundtrip";

    let registered = ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "containerDefinitions": containers(),
            "volumes": [fsx_volume("share", &parameter_arn())],
        }),
        case,
    )
    .await;
    assert_eq!(
        registered["taskDefinition"]["revision"],
        json!(1),
        "case {case:?}: expected revision 1, got {registered}"
    );

    let described = ok(
        &router,
        "DescribeTaskDefinition",
        json!({ "taskDefinition": format!("{family}:1") }),
        case,
    )
    .await;
    let volumes = list(&described["taskDefinition"], "volumes", case);
    let stored = volumes
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the volume back, got {described}"));
    assert_eq!(
        stored["fsxWindowsFileServerVolumeConfiguration"]["authorizationConfig"]
            ["credentialsParameter"],
        json!(parameter_arn()),
        "case {case:?}: the stored volume reports the credential it was given, got {stored}"
    );
    assert_eq!(
        stored["fsxWindowsFileServerVolumeConfiguration"]["fileSystemId"],
        json!("fs-0123456789abcdef0"),
        "case {case:?}: the stored volume reports the file system it was given, got {stored}"
    );

    let revisions = ok(
        &router,
        "ListTaskDefinitions",
        json!({ "familyPrefix": family }),
        case,
    )
    .await;
    assert_eq!(
        list(&revisions, "taskDefinitionArns", case).len(),
        1,
        "case {case:?}: the family holds exactly the one revision it registered, got \
         {revisions}"
    );
}
