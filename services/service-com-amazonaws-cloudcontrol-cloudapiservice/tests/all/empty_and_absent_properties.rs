// SPDX-License-Identifier: CC0-1.0

//! The property a resource CARRIES, as Cloud Control API reports it: exactly what the
//! OWNING service reports, with no empty value invented for a property the resource holds
//! none of — and no property dropped because the structure it carries is empty.
//!
//! RULE: a resource model carries the properties the resource itself carries, read off the
//! owning service's own answer — so a property the owning service reports is in the model
//! with exactly the value it reports, however empty that value is, and a property that
//! service reports no member for is absent from the model rather than invented as an empty
//! value. A client that reads the model back to decide what to change (a drift read, a patch
//! built from the reported model) then sees what the resource holds, instead of computing a
//! spurious difference for a property neither side carries or a spurious add for a property
//! it configured empty.
//!
//! `AWS::Lambda::Function` is the type driven here, over the property whose value is itself a
//! structure of one map (`Environment`, whose `Variables` is "environment variables that are
//! accessible from function code during execution"). AWS Lambda reports
//! `FunctionConfiguration$Environment` for a function some call CONFIGURED an environment for,
//! carrying the variables it holds — of which there may be none — and reports no such member
//! for a function no call ever configured one for. The fact is the OWNING service's —
//! `GetFunction` is what answers the member — so each row asserts AWS Lambda's own read beside
//! the Cloud Control model, and the rows are created through BOTH write paths (this service's
//! `CreateResource` and AWS Lambda's own `CreateFunction`), because the model is the
//! function's own however it was created.
//!
//! The rows differ along what the rule generalises over: how the create states the property
//! (absent, present but carrying no member, present carrying an empty map, present carrying
//! variables) and which API performed the create. One further row drives the property through
//! the owning service's own update, because what the model reports has to follow a CHANGE
//! rather than only a create.
//!
//! The harness is [`crate::emulator`]'s, which mounts this service and AWS Lambda on ONE
//! engine — the shape `core/router/src/lib.rs` mounts them in — so the model is built from
//! the records AWS Lambda's own handlers wrote.

use std::io::Write;

use serde_json::{json, Value};

use crate::emulator::{properties_of, text, Emulator};

/// The type under test.
const TYPE_NAME: &str = "AWS::Lambda::Function";

/// The property that carries the type's primary identifier.
const FUNCTION_NAME: &str = "FunctionName";

/// The property under test, and the member its structure carries.
const ENVIRONMENT: &str = "Environment";
const VARIABLES: &str = "Variables";

/// The role a function created here runs as: AWS Lambda serves a create naming a role no IAM
/// record is held for, so nothing has to be seeded.
const ROLE: &str = "arn:aws:iam::000000000000:role/a-function-role";

/// The runtime and handler every row's package is loaded through.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// The module the package carries, and its source.
const MODULE: &str = "index.py";
const SOURCE: &str = "def handler(event, context):\n    return {}\n";

/// One deployment package: the source as the only file of a .zip archive, base64-encoded as
/// a JSON request carries a blob member. Built with the maintained implementation of the
/// format, entirely in memory.
fn package() -> String {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive
        .start_file(MODULE, options)
        .expect("the archive takes an entry");
    archive
        .write_all(SOURCE.as_bytes())
        .expect("the entry takes the source");
    let bytes = archive.finish().expect("the archive finishes").into_inner();
    aws_smithy_types::base64::encode(&bytes)
}

/// The model of a function named `name`, carrying `environment` as its `Environment`
/// property where the row states one.
fn model(name: &str, environment: Option<Value>) -> Value {
    let mut model = json!({
        FUNCTION_NAME: name,
        "Role": ROLE,
        "Runtime": RUNTIME,
        "Handler": HANDLER,
        "Code": { "ZipFile": package() },
    });
    if let Some(environment) = environment {
        model[ENVIRONMENT] = environment;
    }
    model
}

/// Which API created the function a row reads back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrote {
    /// This service's own `CreateResource`.
    CloudControl,
    /// AWS Lambda's own `CreateFunction`, over the same model's members.
    OwningService,
}

/// What AWS Lambda's own read reports as the function's `Environment`, or `None` when it
/// reports no such member.
async fn lambda_environment(emulator: &Emulator, name: &str) -> Option<Value> {
    let (status, body) = emulator
        .lambda("GET", &format!("/2015-03-31/functions/{name}"), None)
        .await;
    assert_eq!(
        status, 200,
        "function {name:?}: expected AWS Lambda's own read to report it, got {status} with \
         body {body:?}"
    );
    body["Configuration"].get(ENVIRONMENT).cloned()
}

/// Create the function `model` describes through `wrote`, and answer the Cloud Control model
/// a read of it reports.
async fn created_and_read(emulator: &Emulator, wrote: Wrote, model: &Value) -> Value {
    let name = text(model, FUNCTION_NAME);
    match wrote {
        Wrote::CloudControl => {
            let identifier = emulator.provision(TYPE_NAME, model).await;
            assert_eq!(
                identifier, name,
                "expected the resource to be provisioned under the name its model states"
            );
        }
        Wrote::OwningService => {
            emulator
                .lambda_ok("POST", "/2015-03-31/functions", Some(model))
                .await;
        }
    }
    let fetched = emulator.get(TYPE_NAME, &name).await;
    assert_eq!(
        fetched.0, 200,
        "GetResource {name:?}: expected HTTP 200, got {} with body {:?}",
        fetched.0, fetched.1
    );
    properties_of(&fetched.1["ResourceDescription"])
}

#[tokio::test]
async fn a_property_the_owning_service_reports_is_in_the_model_and_one_it_omits_is_not() {
    // Each row: how the create states `Environment`, and what both reads must then report
    // for it — `None` meaning the property is part of no model and no API answer. The property
    // is the environment the create CONFIGURED, so a create that states it is reported with
    // the variables it holds, empty where it named none (the structure's only member is that
    // map, so stating no member and stating an empty map are one configuration), and only a
    // create that states no property at all is reported with none.
    let rows: [(&str, Option<Value>, Option<Value>); 4] = [
        ("no Environment property at all", None, None),
        (
            "an Environment carrying no member",
            Some(json!({})),
            Some(json!({ VARIABLES: {} })),
        ),
        (
            "an Environment carrying an empty Variables map",
            Some(json!({ VARIABLES: {} })),
            Some(json!({ VARIABLES: {} })),
        ),
        (
            "an Environment carrying variables",
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
        ),
    ];

    for (index, (case, stated, expected)) in rows.into_iter().enumerate() {
        for wrote in [Wrote::CloudControl, Wrote::OwningService] {
            let emulator = Emulator::with_lambda();
            let name = format!("empty-vs-absent-{index}");
            let properties =
                created_and_read(&emulator, wrote, &model(&name, stated.clone())).await;
            assert_eq!(
                properties.get(ENVIRONMENT),
                expected.as_ref(),
                "case {case:?} written through {wrote:?}: expected the model to report \
                 {ENVIRONMENT} as {expected:?}, got {:?} in {properties:?}",
                properties.get(ENVIRONMENT)
            );
            // The fact is the owning service's: the property is reported for the
            // environment the FUNCTION carries, which is what its own read answers — the
            // same value, down to its absence.
            let reported = lambda_environment(&emulator, &name).await;
            assert_eq!(
                reported.as_ref(),
                expected.as_ref(),
                "case {case:?} written through {wrote:?}: expected AWS Lambda's own read to \
                 report {ENVIRONMENT} as {expected:?}, got {reported:?}"
            );
        }
    }
}

/// How long a wait for AWS Lambda to report a function out of the window it provisions one
/// in runs before the case fails, and how often that wait re-reads: a span the clock owes, so
/// the case waits for the STATE it needs rather than for a span of its own.
const ACTIVE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const ACTIVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(20);

/// Wait until AWS Lambda reports `name` ready for another modification: `Active`, with no
/// update of its own still in progress.
async fn await_active(emulator: &Emulator, name: &str) {
    let started = std::time::Instant::now();
    loop {
        let (status, body) = emulator
            .lambda("GET", &format!("/2015-03-31/functions/{name}"), None)
            .await;
        let configuration = &body["Configuration"];
        let state = text(configuration, "State");
        let update = text(configuration, "LastUpdateStatus");
        if status == 200 && state == "Active" && update != "InProgress" {
            return;
        }
        assert!(
            started.elapsed() < ACTIVE_BUDGET,
            "function {name:?}: expected AWS Lambda to report it Active and settled within \
             {ACTIVE_BUDGET:?}, it is still {state:?}/{update:?} (HTTP {status}, body \
             {body:?})"
        );
        tokio::time::sleep(ACTIVE_INTERVAL).await;
    }
}

#[tokio::test]
async fn the_model_follows_every_change_of_the_property() {
    // The property is driven through each of its states by the owning service's own update,
    // so what the model reports is what the function carries NOW rather than what its create
    // stated: no environment at all, then one configured with no variable, then one carrying
    // variables, then an emptied one again — which is still a configured environment.
    let emulator = Emulator::with_lambda();
    let name = "environment-changes-fn";
    let properties = created_and_read(&emulator, Wrote::OwningService, &model(name, None)).await;
    assert_eq!(
        properties.get(ENVIRONMENT),
        None,
        "a function created with no {ENVIRONMENT} carries none, got {:?}",
        properties.get(ENVIRONMENT)
    );

    for (case, applied, expected) in [
        (
            "an update stating an environment with no variables",
            json!({ VARIABLES: {} }),
            Some(json!({ VARIABLES: {} })),
        ),
        (
            "an update stating variables",
            json!({ VARIABLES: { "STAGE": "beta" } }),
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
        ),
        (
            "an update emptying them again",
            json!({ VARIABLES: {} }),
            Some(json!({ VARIABLES: {} })),
        ),
    ] {
        await_active(&emulator, name).await;
        emulator
            .lambda_ok(
                "PUT",
                &format!("/2015-03-31/functions/{name}/configuration"),
                Some(&json!({ ENVIRONMENT: applied })),
            )
            .await;
        let properties = emulator.properties(TYPE_NAME, name).await;
        assert_eq!(
            properties.get(ENVIRONMENT),
            expected.as_ref(),
            "case {case:?}: expected the model to report {ENVIRONMENT} as {expected:?}, got \
             {:?}",
            properties.get(ENVIRONMENT)
        );
    }
}

#[tokio::test]
async fn a_property_the_resource_holds_and_one_it_does_not_are_different_models() {
    // Three functions created the same way but for the property: one configured with a
    // variable, one configured with none, and one never configured with an environment at
    // all. A client that reads a model back to decide what to change keys on which properties
    // are THERE, so a configured property has to be there whatever it holds, and only the
    // unconfigured one may be missing.
    let emulator = Emulator::with_lambda();
    let configured = created_and_read(
        &emulator,
        Wrote::CloudControl,
        &model(
            "configured-env-fn",
            Some(json!({ VARIABLES: { "STAGE": "beta" } })),
        ),
    )
    .await;
    let empty = created_and_read(
        &emulator,
        Wrote::CloudControl,
        &model("empty-env-fn", Some(json!({ VARIABLES: {} }))),
    )
    .await;
    let unconfigured =
        created_and_read(&emulator, Wrote::CloudControl, &model("unconfigured-fn", None)).await;

    assert_eq!(
        configured.get(ENVIRONMENT),
        Some(&json!({ VARIABLES: { "STAGE": "beta" } })),
        "expected the configured function's model to carry {ENVIRONMENT} with the \
         {VARIABLES} it holds, got {:?} in {configured:?}",
        configured.get(ENVIRONMENT)
    );
    assert_eq!(
        empty.get(ENVIRONMENT),
        Some(&json!({ VARIABLES: {} })),
        "expected the function configured with no variable to carry {ENVIRONMENT} with an \
         empty {VARIABLES}, got {:?} in {empty:?}",
        empty.get(ENVIRONMENT)
    );
    assert_eq!(
        unconfigured.get(ENVIRONMENT),
        None,
        "expected the function no call configured an environment for to carry no \
         {ENVIRONMENT}, got {:?} in {unconfigured:?}",
        unconfigured.get(ENVIRONMENT)
    );

    // The property sets differ by that property alone: everything else the two models carry
    // is the same property of the same type, so the distinction a client reads is this one.
    let names_of = |model: &Value| -> Vec<String> {
        model
            .as_object()
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default()
    };
    // The explicitly empty environment is a configured one: its model carries exactly the
    // properties the one configured with a variable carries, so the two are told apart by
    // the property's VALUE and not by its presence.
    assert_eq!(
        names_of(&empty),
        names_of(&configured),
        "expected a configured-but-empty {ENVIRONMENT} to leave the property set unchanged, \
         got {empty:?} against {configured:?}"
    );
    let configured_names = names_of(&configured);
    let unconfigured_names = names_of(&unconfigured);
    let extra: Vec<&String> = configured_names
        .iter()
        .filter(|name| !unconfigured_names.contains(name))
        .collect();
    let missing: Vec<&String> = unconfigured_names
        .iter()
        .filter(|name| !configured_names.contains(name))
        .collect();
    assert_eq!(
        (extra.as_slice(), missing.as_slice()),
        (&[&ENVIRONMENT.to_string()][..], &[][..]),
        "expected the two models to differ by {ENVIRONMENT} alone, got {extra:?} only in the \
         configured model and {missing:?} only in the unconfigured one"
    );
}
