// SPDX-License-Identifier: CC0-1.0

//! The window an integration's `TimeoutInMillis` has to fall in, which the api's PROTOCOL
//! decides, and the sentence a value outside it is refused with.
//!
//! The member's own documentation states both windows: "Custom timeout between 50 and 29,000
//! milliseconds for WebSocket APIs and between 50 and 30,000 milliseconds for HTTP APIs"
//! (`smithy_query(query="doc", shape="CreateIntegrationRequest", member="TimeoutInMillis")`).
//! The shape the member targets carries the WIDER of the two (`range` 50..30000 on
//! `IntegerWithLengthBetween50And30000`), so the boundary validator refuses a value outside
//! that — and a WebSocket api's own ceiling is lower than anything the model can state, so
//! the window is closed here, where the parent api's protocol is known.
//!
//! Both writers of an integration reach this module, so the create and the patch cannot
//! disagree about the ceiling or about the words a refusal carries; the sentence itself is
//! also what the refusal of a value outside the MODELLED range is worded with
//! (`crate::service`), so one window is always stated one way.

use super::*;

/// The largest `TimeoutInMillis` an integration of a WEBSOCKET api may carry: "between 50 and
/// 29,000 milliseconds for WebSocket APIs" (see the module header).
pub const MAX_WEBSOCKET_INTEGRATION_TIMEOUT_MILLIS: i32 = 29_000;

/// The largest `TimeoutInMillis` an integration of an api of `protocol_type` may carry: the
/// WebSocket ceiling for a WebSocket api, and the modelled one — which is the HTTP api's —
/// for every other.
#[must_use]
pub fn max_integration_timeout_millis(protocol_type: &str) -> i32 {
    if protocol_type == WEBSOCKET_PROTOCOL_TYPE {
        MAX_WEBSOCKET_INTEGRATION_TIMEOUT_MILLIS
    } else {
        MAX_INTEGRATION_TIMEOUT_MILLIS
    }
}

/// `Ok(())`, or the sentence an integration whose timeout falls outside its api's window is
/// refused with — the message for the operation's `BadRequestException`.
///
/// A request naming no timeout asks for the default its protocol documents, which is inside
/// the window by construction, so it has nothing to refuse.
pub fn validate_integration_timeout(
    protocol_type: &str,
    timeout_in_millis: Option<i32>,
) -> Result<(), String> {
    let Some(timeout) = timeout_in_millis else {
        return Ok(());
    };
    let max = max_integration_timeout_millis(protocol_type);
    if (MIN_INTEGRATION_TIMEOUT_MILLIS..=max).contains(&timeout) {
        return Ok(());
    }
    Err(integration_timeout_range_message(max))
}

/// The sentence that refusal carries: the whole window the timeout has to fall in, in the
/// member's own unit, whichever bound the value sat outside of.
#[must_use]
pub fn integration_timeout_range_message(max: i32) -> String {
    format!("Timeout should be between {MIN_INTEGRATION_TIMEOUT_MILLIS} ms and {max} ms")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_protocols_window_is_closed_at_its_own_ceiling() {
        let cases = [
            ("a WebSocket api at the lower bound", WEBSOCKET_PROTOCOL_TYPE, 50, true),
            ("a WebSocket api below the lower bound", WEBSOCKET_PROTOCOL_TYPE, 49, false),
            ("a WebSocket api at its ceiling", WEBSOCKET_PROTOCOL_TYPE, 29_000, true),
            (
                "a WebSocket api one millisecond over its ceiling",
                WEBSOCKET_PROTOCOL_TYPE,
                29_001,
                false,
            ),
            (
                "a WebSocket api at the modelled ceiling",
                WEBSOCKET_PROTOCOL_TYPE,
                30_000,
                false,
            ),
            ("an HTTP api at the lower bound", HTTP_PROTOCOL_TYPE, 50, true),
            ("an HTTP api above the WebSocket ceiling", HTTP_PROTOCOL_TYPE, 29_001, true),
            ("an HTTP api at its ceiling", HTTP_PROTOCOL_TYPE, 30_000, true),
            (
                "an HTTP api one millisecond over its ceiling",
                HTTP_PROTOCOL_TYPE,
                30_001,
                false,
            ),
        ];
        for (case, protocol_type, timeout, admitted) in cases {
            let outcome = validate_integration_timeout(protocol_type, Some(timeout));
            assert_eq!(
                outcome.is_ok(),
                admitted,
                "case {case:?}: expected admitted {admitted}, got {outcome:?}"
            );
        }
        assert!(
            validate_integration_timeout(WEBSOCKET_PROTOCOL_TYPE, None).is_ok(),
            "case \"a request naming no timeout\": expected the protocol's default to be \
             accepted"
        );
    }

    #[test]
    fn the_refusal_states_the_window_of_the_api_it_refused() {
        assert_eq!(
            validate_integration_timeout(WEBSOCKET_PROTOCOL_TYPE, Some(30_000)),
            Err("Timeout should be between 50 ms and 29000 ms".to_string()),
            "case \"a WebSocket api at the modelled ceiling\": expected the WebSocket window"
        );
        assert_eq!(
            validate_integration_timeout(HTTP_PROTOCOL_TYPE, Some(30_001)),
            Err("Timeout should be between 50 ms and 30000 ms".to_string()),
            "case \"an HTTP api over its ceiling\": expected the HTTP window"
        );
    }
}
