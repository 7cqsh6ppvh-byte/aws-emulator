// SPDX-License-Identifier: CC0-1.0

//! What an operation that takes no Amazon Resource Name answers for one, end to end over the
//! front door.
//!
//! RULE under test: **an operation whose name member documents "You can't enter the Amazon
//! Resource Name (ARN) for a parameter, only the parameter name itself" REFUSES a name written
//! as an ARN — 400 `ValidationException` saying so — rather than resolving it to nothing and
//! reporting the parameter absent.** The two mean opposite things to a caller: a parameter
//! spelled by its ARN is usually a parameter that is really there, so "not found" sends the
//! client back to retry the same ARN forever, while the refusal tells it to send the name.
//!
//! The members carrying that note are `DeleteParameter$Name`, `DeleteParameters$Names`,
//! `LabelParameterVersion$Name` and `UnlabelParameterVersion$Name`
//! (`smithy_query(query="doc", shape="DeleteParameterRequest", member="Name")` and its
//! siblings); the rows below drive all four. The ARN SPELLINGS differ along what the rule
//! generalises over — the fields a parameter ARN may leave empty, a selector on the end of
//! one, and an ARN of another service and resource type — because what is refused is the ARN
//! FORM and not one ARN that happens to resolve.
//!
//! The operations whose own documentation takes "the name or Amazon Resource Name (ARN) of the
//! parameter" are the control: the same ARN resolves there, so the refusal is about the
//! operations that document none rather than about ARNs.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body. Nothing reaches into the
//! state struct: every refusal is checked against the parameter a put really created.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router, ACCOUNT, REGION};

/// The sentence the service refuses such a call with: wholly fixed text, naming nothing of
/// the request.
const ARN_UNSUPPORTED: &str = "Parameter ARN is not supported for this operation.";

/// The label the parameter under test carries, so a refused label call can be shown to have
/// changed nothing.
const LABEL: &str = "Production";

/// The parameter every row addresses, and the value it holds.
const NAME: &str = "/arn/refusals/leaf";

/// See [`NAME`].
const VALUE: &str = "held";

/// The request body `operation` carries for `name`: the label calls name the version they
/// act on, the batch delete takes a list.
fn body(operation: &str, name: &str) -> Value {
    match operation {
        "DeleteParameters" => json!({ "Names": [name] }),
        "LabelParameterVersion" => json!({ "Name": name, "ParameterVersion": 1, "Labels": [LABEL] }),
        "UnlabelParameterVersion" => {
            json!({ "Name": name, "ParameterVersion": 1, "Labels": [LABEL] })
        }
        _ => json!({ "Name": name }),
    }
}

/// Create the parameter under test and attach [`LABEL`] to its only version.
async fn seed(router: &MultiServiceRouter) {
    let (status, written) = call(
        router,
        "PutParameter",
        &json!({ "Name": NAME, "Type": "String", "Value": VALUE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the parameter under test to be written, got {status} {written}"
    );
    let (status, labelled) = call(
        router,
        "LabelParameterVersion",
        &json!({ "Name": NAME, "ParameterVersion": 1, "Labels": [LABEL] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the label to be attached, got {status} {labelled}"
    );
}

/// Assert the parameter under test still holds its version, its value and its label.
async fn unchanged(router: &MultiServiceRouter, case: &str) {
    let (status, read) = call(router, "GetParameter", &json!({ "Name": NAME })).await;
    let parameter = &read["Parameter"];
    assert_eq!(
        (
            status,
            parameter["Value"].as_str(),
            parameter["Version"].as_i64(),
        ),
        (200, Some(VALUE), Some(1)),
        "case {case:?}: the refused call must change nothing, got {status} {read}"
    );
    let (status, selected) = call(
        router,
        "GetParameter",
        &json!({ "Name": format!("{NAME}:{LABEL}") }),
    )
    .await;
    assert_eq!(
        (status, selected["Parameter"]["Version"].as_i64()),
        (200, Some(1)),
        "case {case:?}: the refused call must leave the label where it was, got {status} \
         {selected}"
    );
}

/// Every operation that documents no ARN refuses one, with the same sentence, for every
/// spelling of an ARN — and changes nothing.
#[tokio::test]
async fn an_operation_that_takes_no_arn_refuses_one() {
    let router = router();
    seed(&router).await;

    // (case, the ARN the call carries). The emptiable fields are the spellings AWS writes an
    // account-less or Region-less resource in, and the last two rows are an ARN this service
    // could never resolve to a parameter of this account at all.
    let spellings: Vec<(String, String)> = vec![
        (
            "a full parameter ARN of this account and Region".to_string(),
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{NAME}"),
        ),
        (
            "the same ARN with no account".to_string(),
            format!("arn:aws:ssm:{REGION}::parameter{NAME}"),
        ),
        (
            "the same ARN with no Region".to_string(),
            format!("arn:aws:ssm::{ACCOUNT}:parameter{NAME}"),
        ),
        (
            "a parameter ARN carrying a version selector".to_string(),
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{NAME}:1"),
        ),
        (
            "a parameter ARN of another account".to_string(),
            format!("arn:aws:ssm:{REGION}:111122223333:parameter{NAME}"),
        ),
        (
            "an ARN of another resource type of this service".to_string(),
            format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document{NAME}"),
        ),
        (
            "an ARN of another service entirely".to_string(),
            format!("arn:aws:s3:::my-bucket{NAME}"),
        ),
    ];

    for operation in [
        "DeleteParameter",
        "DeleteParameters",
        "LabelParameterVersion",
        "UnlabelParameterVersion",
    ] {
        for (spelling, arn) in &spellings {
            let case = format!("{operation} with {spelling} ({arn})");
            let (status, refused) = call(&router, operation, &body(operation, arn)).await;
            assert_eq!(
                (status, error_code(&refused), error_message(&refused)),
                (400, "ValidationException".to_string(), ARN_UNSUPPORTED.to_string()),
                "case {case:?}: expected the ARN to be refused, got {status} {refused}"
            );
            assert!(
                !error_message(&refused).contains(arn.as_str()),
                "case {case:?}: the sentence carries nothing of the request, got {}",
                error_message(&refused)
            );
            unchanged(&router, &case).await;
        }
    }
}

/// The same operations serve the parameter's NAME, so what each refused above is the ARN form
/// and not the parameter: the label calls move the label and the deletes remove the parameter.
#[tokio::test]
async fn the_same_operations_serve_the_parameter_name() {
    let router = router();
    seed(&router).await;

    for operation in ["UnlabelParameterVersion", "LabelParameterVersion"] {
        let (status, served) = call(&router, operation, &body(operation, NAME)).await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected the parameter name to be served, got {status} {served}"
        );
    }
    for operation in ["DeleteParameter", "DeleteParameters"] {
        // Each delete is given its own parameter, so both are served.
        let name = format!("{NAME}/{operation}");
        let (status, written) = call(
            &router,
            "PutParameter",
            &json!({ "Name": name, "Type": "String", "Value": VALUE }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected the parameter to be written, got {status} {written}"
        );
        let (status, deleted) = call(&router, operation, &body(operation, &name)).await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected the parameter name to be served, got {status} \
             {deleted}"
        );
        if operation == "DeleteParameters" {
            assert_eq!(
                deleted["DeletedParameters"].as_array().map(Vec::len),
                Some(1),
                "case {operation:?}: expected the name to be reported deleted, got {deleted}"
            );
        }
        let (status, read) = call(&router, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (400, "ParameterNotFound"),
            "case {operation:?}: expected the parameter to be gone, got {status} {read}"
        );
    }
}

/// An operation whose own documentation takes "the name or Amazon Resource Name (ARN) of the
/// parameter" resolves the ARN: the refusal above belongs to the operations that document
/// none.
#[tokio::test]
async fn an_operation_that_takes_an_arn_still_resolves_one() {
    let router = router();
    seed(&router).await;
    let arn = format!("arn:aws:ssm:{REGION}:{ACCOUNT}:parameter{NAME}");

    let (status, read) = call(&router, "GetParameter", &json!({ "Name": arn })).await;
    assert_eq!(
        (status, read["Parameter"]["Value"].as_str()),
        (200, Some(VALUE)),
        "case \"GetParameter\": expected the ARN to resolve, got {status} {read}"
    );

    let (status, history) = call(&router, "GetParameterHistory", &json!({ "Name": arn })).await;
    assert_eq!(
        (status, history["Parameters"].as_array().map(Vec::len)),
        (200, Some(1)),
        "case \"GetParameterHistory\": expected the ARN to resolve, got {status} {history}"
    );

    let (status, batch) = call(&router, "GetParameters", &json!({ "Names": [arn] })).await;
    assert_eq!(
        (status, batch["Parameters"].as_array().map(Vec::len)),
        (200, Some(1)),
        "case \"GetParameters\": expected the ARN to resolve, got {status} {batch}"
    );
}
