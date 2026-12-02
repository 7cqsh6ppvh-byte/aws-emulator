// SPDX-License-Identifier: CC0-1.0

//! What the `FunctionSizeLimitExceeded` refusal CARRIES, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and error serialization — the same path
//! a client takes.
//!
//! RULE: `FunctionSizeLimitExceeded` is the modelled refusal for function code past
//! CloudFront's published function-size quota (HTTP 413, its only member an OPTIONAL `Message`
//! — `smithy_query(query="shape",shape="FunctionSizeLimitExceeded")`), and the service answers
//! it with the code and the status ALONE: no sentence, so nothing of the request (the size it
//! carried, the name it named) and nothing of the service (the quota itself) travels on the
//! wire for this class. The shape's documentation prose ("The function is too large. For more
//! information, see Quotas …") is documentation, not a wire message.
//!
//! The rule is a property of the ERROR CLASS rather than of one request, so the rows span what
//! it generalises over: every call that stores function code — `CreateFunction` and
//! `UpdateFunction` — over sizes from one byte past the quota up to the largest `FunctionBlob`
//! the model admits (`length 1..40960`), which is the whole range in which the refusal is
//! reachable at all. The positive controls beside them are the sizes inside the quota, which
//! must still be accepted and still be readable afterwards.
//!
//! The harness (the router, the request builder and the function callers) is the function
//! suites', reused rather than copied.

use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::MAX_FUNCTION_CODE_BYTES;
use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{emulator, Answer};
use crate::function_lifecycle::{
    create_function, describe_function, get_function, Create, VIEWER_REQUEST_CODE,
};
use crate::function_update::update_function;

/// The largest `FunctionCode` the model admits on the wire (`FunctionBlob`, `length 1..40960`),
/// spelled out here rather than taken from the crate: code of exactly this size is INSIDE the
/// model and so reaches the handler, which is what makes the quota refusal reachable.
const MODELLED_MAX_CODE_BYTES: usize = 40_960;

/// The error code the refusal states, spelled out here so a reworded code fails this suite.
const SIZE_LIMIT_CODE: &str = "FunctionSizeLimitExceeded";

/// One case: how large the submitted code is, and what the service does with it.
struct Sized {
    case: &'static str,
    bytes: usize,
    /// Whether the quota admits code of this size.
    accepted: bool,
}

/// The sizes the rule is asserted over: the whole range the refusal is reachable in, and the
/// sizes inside the quota as the positive controls.
fn rows() -> Vec<Sized> {
    vec![
        Sized {
            case: "the smallest code the model admits",
            bytes: 1,
            accepted: true,
        },
        Sized {
            case: "code well inside the quota",
            bytes: MAX_FUNCTION_CODE_BYTES / 2,
            accepted: true,
        },
        Sized {
            case: "one byte under the quota",
            bytes: MAX_FUNCTION_CODE_BYTES - 1,
            accepted: true,
        },
        Sized {
            case: "exactly the quota",
            bytes: MAX_FUNCTION_CODE_BYTES,
            accepted: true,
        },
        Sized {
            case: "one byte past the quota",
            bytes: MAX_FUNCTION_CODE_BYTES + 1,
            accepted: false,
        },
        Sized {
            case: "twice the quota",
            bytes: MAX_FUNCTION_CODE_BYTES * 2,
            accepted: false,
        },
        Sized {
            case: "one byte under the largest code the model admits",
            bytes: MODELLED_MAX_CODE_BYTES - 1,
            accepted: false,
        },
        Sized {
            case: "exactly the largest code the model admits",
            bytes: MODELLED_MAX_CODE_BYTES,
            accepted: false,
        },
    ]
}

/// A syntactically valid handler padded to `bytes`, so the only thing a row varies is the SIZE
/// of the code and not whether it is code at all.
///
/// The padding is a trailing comment, which keeps every row's body a handler the runtime could
/// load; a size smaller than that handler is filled with the comment alone.
fn padded_code(bytes: usize) -> Vec<u8> {
    let handler = VIEWER_REQUEST_CODE.as_bytes();
    let mut code: Vec<u8> = if handler.len() <= bytes {
        handler.to_vec()
    } else {
        Vec::new()
    };
    if code.len() < bytes {
        code.extend_from_slice(b"//");
    }
    while code.len() < bytes {
        code.push(b'x');
    }
    code.truncate(bytes);
    code
}

/// The create one row submits, under the function name `name`.
fn create(name: &str, bytes: usize) -> Create {
    Create {
        case: "sized function code",
        name: name.to_string(),
        comment: "the function an emulator test submits".to_string(),
        runtime: "cloudfront-js-2.0",
        code: padded_code(bytes),
        associations: Vec::new(),
        tags: Vec::new(),
    }
}

/// Assert that `answer` is the size refusal as the service sends it: HTTP 413, the code, and NO
/// message — neither as a member a reader can find nor as an element in the document.
fn assert_size_refusal(answer: &Answer, case: &str, name: &str) {
    assert_eq!(
        answer.status, 413,
        "case {case:?}: expected HTTP 413, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        SIZE_LIMIT_CODE,
        "case {case:?}: expected {SIZE_LIMIT_CODE}, got {:?} in {}",
        answer.error_code(),
        answer.raw
    );
    let message = answer.root().find_text("Message").map(str::to_string);
    assert_eq!(
        message, None,
        "case {case:?}: expected no Message member, got {message:?} in {}",
        answer.raw
    );
    assert!(
        !answer.raw.contains("<Message"),
        "case {case:?}: expected no Message element at all, got {}",
        answer.raw
    );
    assert!(
        !answer.raw.contains(name),
        "case {case:?}: the refusal echoed the function name back in {}",
        answer.raw
    );
}

/// Create the function `name` with code of `bytes` bytes and assert the create was accepted,
/// reporting the version token it minted.
async fn seeded(router: &MultiServiceRouter, name: &str, bytes: usize) -> String {
    let answer = create_function(router, &create(name, bytes).xml()).await;
    assert_eq!(
        answer.status, 201,
        "seeding {name:?}: expected HTTP 201 for {bytes} bytes, got {} with {}",
        answer.status, answer.raw
    );
    let etag = answer.header("etag").to_string();
    assert!(
        !etag.is_empty(),
        "seeding {name:?}: the create must hand back a version token, got {}",
        answer.raw
    );
    etag
}

/// RULE: a create whose code is past the quota is refused 413 `FunctionSizeLimitExceeded` with
/// no message at all, and stores nothing; a create inside the quota is accepted and readable.
#[tokio::test]
async fn a_create_past_the_quota_is_refused_with_no_message() {
    let router = emulator();

    for row in rows() {
        let name = format!("sized_create_{}", row.bytes);
        let answer = create_function(&router, &create(&name, row.bytes).xml()).await;
        if row.accepted {
            assert_eq!(
                answer.status, 201,
                "case {:?}: expected HTTP 201 for {} bytes, got {} with {}",
                row.case, row.bytes, answer.status, answer.raw
            );
            let code = get_function(&router, &name, None).await;
            assert_eq!(
                code.status, 200,
                "case {:?}: the accepted function must be readable, got {}",
                row.case, code.status
            );
            assert_eq!(
                code.body.len(),
                row.bytes,
                "case {:?}: expected {} bytes of code back, got {}",
                row.case,
                row.bytes,
                code.body.len()
            );
            continue;
        }

        assert_size_refusal(&answer, row.case, &name);

        // The refusal stored nothing: the name it named is still unused.
        let described = describe_function(&router, &name, None).await;
        assert_eq!(
            described.status, 404,
            "case {:?}: expected HTTP 404 from the describe of a refused create, got {} with {}",
            row.case, described.status, described.raw
        );
        assert_eq!(
            described.error_code(),
            "NoSuchFunctionExists",
            "case {:?}: expected NoSuchFunctionExists, got {}",
            row.case,
            described.raw
        );
    }
}

/// RULE: the same refusal, carrying the same nothing, on the other call that stores function
/// code — and the stored code is exactly what it was, so the refusal changed nothing.
#[tokio::test]
async fn an_update_past_the_quota_is_refused_with_no_message() {
    let router = emulator();
    let name = "sized_update_target";
    let stored = MAX_FUNCTION_CODE_BYTES / 4;
    let etag = seeded(&router, name, stored).await;

    for row in rows().into_iter().filter(|row| !row.accepted) {
        let answer = update_function(&router, name, &create(name, row.bytes), Some(&etag)).await;
        assert_size_refusal(&answer, row.case, name);

        // Nothing moved: the code, its length and the version token all stand, so the next row
        // submits under the same precondition.
        let code = get_function(&router, name, None).await;
        assert_eq!(
            code.status, 200,
            "case {:?}: the stored function must still be readable, got {}",
            row.case, code.status
        );
        assert_eq!(
            code.body,
            padded_code(stored),
            "case {:?}: the refused update must leave the stored code as it was, got {} bytes",
            row.case,
            code.body.len()
        );
        assert_eq!(
            code.etag, etag,
            "case {:?}: the refused update must leave the version token as it was, got {:?}",
            row.case, code.etag
        );
    }

    // The control: an update INSIDE the quota lands, so the refusals above are about the size
    // and nothing else.
    let inside = MAX_FUNCTION_CODE_BYTES;
    let accepted = update_function(&router, name, &create(name, inside), Some(&etag)).await;
    assert_eq!(
        accepted.status, 200,
        "the update inside the quota must land, got {} with {}",
        accepted.status, accepted.raw
    );
    let code = get_function(&router, name, None).await;
    assert_eq!(
        code.body.len(),
        inside,
        "the accepted update must store its code, got {} bytes",
        code.body.len()
    );
}
