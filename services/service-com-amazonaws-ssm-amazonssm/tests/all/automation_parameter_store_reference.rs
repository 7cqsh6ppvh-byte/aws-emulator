// SPDX-License-Identifier: CC0-1.0

//! The Parameter Store references an Automation runbook's parameter values carry:
//! `{{ssm:<parameter name>}}`, resolved before the runbook's steps run.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — and what a step did with
//! the value is read back through Parameter Store's own operations, so what is asserted is
//! the effect a client sees.
//!
//! The rules under test:
//!
//! * "To reference a parameter you created in Parameter Store, you can reference the
//!   parameter using `{{ssm:parameter-name}}`": such a reference in a runbook parameter's
//!   value — the default the runbook declares, or the value the start supplies — is resolved
//!   to that parameter's current value before the steps run, so a step is handed the value
//!   and not the reference;
//! * a reference this Region holds no parameter for, and one naming a `SecureString` (which
//!   that form does not read), are left standing exactly as the runbook wrote them: nothing
//!   is substituted for a value the store does not serve that form.
//!
//! An automation is `Pending` until the service picks it up, so the cases move the clock to
//! that instant through the service's own state (`automation_step_actions::pick_up`) rather
//! than sleeping for it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_step_actions::{at_rest, pick_up, runbook, started, step, text};
use crate::parameter_store::{call, router_with_engine};

/// The parameter the references below name.
const SOURCE: &str = "/reference/source";

/// The value a client stored in [`SOURCE`].
const SOURCE_VALUE: &str = "1.2.3";

/// A `SecureString` the non-secure reference form does not read.
const SEALED: &str = "/reference/sealed";

/// Store one parameter, asserting the write succeeded.
async fn put(router: &MultiServiceRouter, name: &str, value: &str, type_: &str) {
    let (status, stored) = call(
        router,
        "PutParameter",
        &json!({"Name": name, "Value": value, "Type": type_, "Overwrite": true}),
    )
    .await;
    assert_eq!(
        status, 200,
        "the parameter {name} must be stored first, got {status} with {stored:?}"
    );
}

/// One parameter as Parameter Store reports it, or `None` when this Region holds none.
async fn parameter(router: &MultiServiceRouter, name: &str) -> Option<Value> {
    let (status, response) = call(router, "GetParameter", &json!({"Name": name})).await;
    (status == 200).then(|| response["Parameter"].clone())
}

/// A document name for one row of a table ([`CreateDocument`]'s `Name` pattern).
fn document_name(prefix: &str, case: &str) -> String {
    let case: String = case
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
        .collect();
    format!("{prefix}-{case}")
}

/// A runbook whose one step WRITES the value of its `Version` parameter into `target`, so
/// what the step was handed is state a client can read back.
fn writing_runbook(default: &str, target: &str) -> Value {
    json!({
        "schemaVersion": "0.3",
        "parameters": {"Version": {"type": "String", "default": default}},
        "mainSteps": [{
            "name": "write",
            "action": "aws:executeAwsApi",
            "inputs": {
                "Service": "ssm",
                "Api": "PutParameter",
                "Name": target,
                "Value": "{{ Version }}",
                "Type": "String",
            },
        }],
    })
}

/// One row of the table: the value the runbook parameter carries, whether the start supplies
/// one of its own, and the value the step must write.
struct ReferenceRow {
    case: &'static str,
    /// The default the runbook declares for its `Version` parameter.
    default: &'static str,
    /// The value the start supplies for it, where it supplies one.
    supplied: Option<&'static str>,
    /// The value the step must have been handed.
    written: String,
}

/// A `{{ssm:…}}` reference in a runbook parameter's value is resolved before the step runs.
#[tokio::test]
async fn a_parameter_store_reference_is_resolved_before_the_step_runs() {
    let (router, engine) = router_with_engine();
    put(&router, SOURCE, SOURCE_VALUE, "String").await;

    // One row per axis the rule generalises over: where the reference stands (a declared
    // default, a supplied value), how it is written (on its own, inside a larger text, with
    // space inside the braces), and a value carrying no reference at all.
    let rows = vec![
        ReferenceRow {
            case: "a default that is the reference",
            default: "{{ssm:/reference/source}}",
            supplied: None,
            written: SOURCE_VALUE.to_string(),
        },
        ReferenceRow {
            case: "a default whose reference carries spaces",
            default: "{{ ssm:/reference/source }}",
            supplied: None,
            written: SOURCE_VALUE.to_string(),
        },
        ReferenceRow {
            case: "a default mentioning the reference inside a larger text",
            default: "release-{{ssm:/reference/source}}",
            supplied: None,
            written: format!("release-{SOURCE_VALUE}"),
        },
        ReferenceRow {
            case: "a supplied value that is the reference",
            default: "unused",
            supplied: Some("{{ssm:/reference/source}}"),
            written: SOURCE_VALUE.to_string(),
        },
        ReferenceRow {
            case: "a default carrying no reference",
            default: "plain",
            supplied: None,
            written: "plain".to_string(),
        },
    ];

    for ReferenceRow {
        case,
        default,
        supplied,
        written,
    } in rows
    {
        let name = document_name("Reference", case);
        let target = format!("/reference/written/{name}");
        runbook(&router, &name, &writing_runbook(default, &target)).await;
        let mut start = json!({"DocumentName": name});
        if let Some(supplied) = supplied {
            start["Parameters"] = json!({"Version": [supplied]});
        }
        let id = started(&router, case, &start).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        assert_eq!(
            text(&execution, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected the runbook to run to Success, got {execution}"
        );
        let held = parameter(&router, &target).await;
        assert_eq!(
            held.as_ref().map(|held| text(held, "Value")),
            Some(written.clone()),
            "case {case:?}: expected the step to have written {written:?}, got {held:?}"
        );
    }
}

/// A reference this store does not serve through that form is left standing: nothing is
/// substituted for it, so the step is handed the reference exactly as the runbook wrote it.
#[tokio::test]
async fn a_reference_the_store_does_not_serve_is_left_standing() {
    let (router, engine) = router_with_engine();
    put(&router, SEALED, "the-sealed-value", "SecureString").await;

    // (case, the default the runbook declares)
    let rows = vec![
        (
            "a name no parameter of this Region carries",
            "{{ssm:/reference/never-stored}}",
        ),
        ("a SecureString, which that form does not read", "{{ssm:/reference/sealed}}"),
    ];

    for (case, default) in rows {
        let name = document_name("Standing", case);
        let target = format!("/reference/standing/{name}");
        runbook(&router, &name, &writing_runbook(default, &target)).await;
        let id = started(&router, case, &json!({"DocumentName": name})).await;
        pick_up(&engine);
        let execution = at_rest(&router, case, &id).await;

        let written = step(&execution, "write");
        let value = text(&written["Inputs"], "Value");
        assert!(
            value.contains("{{ssm:"),
            "case {case:?}: expected the reference to reach the step as the runbook wrote it, \
             got {written}"
        );
        assert!(
            !value.contains("the-sealed-value"),
            "case {case:?}: expected no value to be substituted for a reference this form does \
             not serve, got {written}"
        );
        assert_eq!(
            parameter(&router, &target).await,
            None,
            "case {case:?}: expected the step's write to have been refused, so nothing is \
             stored at {target}"
        );
    }
}
