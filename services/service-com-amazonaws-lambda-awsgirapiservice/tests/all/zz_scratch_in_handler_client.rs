// SPDX-License-Identifier: CC0-1.0

//! What a function's `Timeout` has room for when the handler builds its SDK CLIENT inside
//! itself: "the amount of time (in seconds) that Lambda allows a function to run before
//! stopping it".
//!
//! RULE: that span bounds the handler's own run, and a handler whose work is to build an SDK
//! client and make one call with it gets through it inside every `Timeout` the model allows —
//! down to the smallest one, and so inside the default a create that states none takes.
//!
//! [`crate::handler_span_is_the_guests_own_work`] states the same rule for the handler a
//! managed runtime's own guidance describes, which builds its client at MODULE scope, where the
//! work happens in the initialization the `Timeout` does not bound. The rows here are the other
//! way a client is written — built per invocation, inside the span — which is what a handler
//! that reads its target from the event does, and is the shape an event-source relay is often
//! written in.
//!
//! The rows differ along what the rule generalises over: the `Timeout` the function is
//! configured with (the smallest the model allows and the default a create takes) and how many
//! calls the handler makes with the client it built.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    call, call_sqs, create_queue, create_running_function, router_with_queues,
};

/// The smallest `Timeout` the model allows (`smithy_query(query="shape",shape="Timeout")`:
/// `@range(min: 1)`), and the one a create that states no `Timeout` takes — AWS's documented
/// default of 3 seconds.
const SMALLEST_TIMEOUT: i64 = 1;
/// See [`SMALLEST_TIMEOUT`].
const DEFAULT_TIMEOUT: i64 = 3;

/// A handler that builds its client INSIDE itself and then makes `sends` calls with it.
fn in_handler_relay(sends: usize) -> String {
    format!(
        "import json\n\
         import os\n\
         \n\
         import boto3\n\
         \n\
         \n\
         def lambda_handler(event, context):\n    \
             queues = boto3.client(\"sqs\")\n    \
             for index in range({sends}):\n        \
                 queues.send_message(\n            \
                     QueueUrl=os.environ[\"SINK_URL\"], MessageBody=json.dumps(event)\n        \
                 )\n    \
             return {{\"sent\": {sends}}}\n"
    )
}

/// `Invoke` of `function` with `event`: its status, the function error it reports and the value
/// it answered.
async fn invoke(
    router: &MultiServiceRouter,
    function: &str,
    event: &Value,
) -> (u16, String, Value) {
    let answered = call(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/invocations"),
        event,
    )
    .await;
    (
        answered.status,
        answered.header("x-amz-function-error").unwrap_or_default(),
        answered.json(),
    )
}

/// RULE: building an SDK client inside the handler and calling with it is work every `Timeout`
/// the model allows has room for, the default a create takes included.
#[tokio::test]
async fn a_client_built_inside_the_handler_is_work_its_timeout_has_room_for() {
    // (case, the function's `Timeout`, how many sends its handler makes)
    let rows: &[(&str, i64, usize)] = &[
        (
            "the smallest Timeout the model allows, one send",
            SMALLEST_TIMEOUT,
            1,
        ),
        ("the default Timeout a create takes, one send", DEFAULT_TIMEOUT, 1),
        (
            "the default Timeout a create takes, several sends",
            DEFAULT_TIMEOUT,
            3,
        ),
    ];
    for (index, (case, timeout, sends)) in rows.iter().enumerate() {
        let router = router_with_queues();
        let (sink_url, _) =
            create_queue(&router, case, &format!("in-handler-sink-{index}"), &json!({})).await;
        let function = format!("in-handler-relay-{index}");
        create_running_function(
            &router,
            case,
            &function,
            &in_handler_relay(*sends),
            *timeout,
            &json!({ "SINK_URL": sink_url }),
        )
        .await;

        let (status, function_error, answered) =
            invoke(&router, &function, &json!({ "marker": case })).await;
        assert_eq!(
            (status, function_error.as_str()),
            (200, ""),
            "case {case:?}: a handler that builds its client and makes {sends} call(s) must \
             answer inside a Timeout of {timeout}s, got {status} {function_error:?} {answered}"
        );
        assert_eq!(
            answered,
            json!({ "sent": sends }),
            "case {case:?}: expected the handler's own value, got {answered}"
        );

        // And the calls really happened: the sink holds one message per send.
        let (status, received) = call_sqs(
            &router,
            "ReceiveMessage",
            &json!({ "QueueUrl": sink_url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ReceiveMessage to answer 200, got {status} {received}"
        );
        let held = received["Messages"].as_array().map_or(0, Vec::len);
        assert_eq!(
            held, *sends,
            "case {case:?}: the handler's {sends} send(s) must each have put a message on the \
             sink, which holds {held}: {received}"
        );
    }
}
