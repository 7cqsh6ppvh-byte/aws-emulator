Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5df89a88648f250c32f3668f018002a02638e56f

# src/service.rs documents `override_routing_error` twice, and the second bullet states the default this service does not keep

_Filed: 2026-12-03T08:43:05Z_
_Operation: GetComponent | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5df89a88648f250c32f3668f018002a02638e56f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service.rs` opens with the list of behavioural seams this service owns, headed "Five opt-in seams are yours to change". `override_routing_error` appears TWICE in that list with contradictory content. The first bullet (lines 34-37) states what this service actually does: it renders the framework's routing failure and then finishes it through `front_door`, "so a response that named no operation declares the same media type and validator as one that did". The second bullet (lines 46-49) states the opposite: "The default returns `None`, so the entry renders the protocol-correct default (query -> 400 InvalidAction, awsJson -> 404, …). Return `Some(resp)` to answer in your own envelope if desired." The implementation under both bullets returns `Some(front_door::served(...))` (line 206), never `None`, so the second bullet describes an unedited scaffold this file is not, and it also names renderings (`400 InvalidAction`, `404`) for protocols this restJson1 service does not use — the crate's own test pins 501 for that path.

Nothing on the wire moves today, which is why this is LOW. The defect is that the file states two different rules for one seam, so neither can be trusted: an editor reading the second bullet ("the default returns None") and restoring that default would remove `front_door::served` from the routing-error path and drop the charset-qualified `content-type` and the `ETag` that `tests/all/response_front_door.rs` asserts for a request this service claims but cannot route. It is attributed to `GetComponent` only because this seam list has no operation of its own: every operation of this service, `GetComponent` included, is served through the single response path these same bullets describe (`override_operation` -> `UntypedErrorOperation` -> `front_door::served`).

## Evidence

The header and the FIRST bullet — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/service.rs:16-17 and :34-37:

    //! Five opt-in seams are yours to change; every one defaults to the framework's
    //! own behaviour, so an unedited service still routes and answers correctly:
    ...
    //! - `override_routing_error` — see below: this service renders the framework's own
    //!   routing failure and then finishes it through [`front_door`] too, so a response
    //!   that named no operation declares the same media type and validator as one that
    //!   did.

The SECOND bullet for the same seam, four lines later — src/service.rs:46-49:

    //! - `override_routing_error` — how this service words a request that reached it
    //!   but named no modeled operation. The default returns `None`, so the entry
    //!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
    //!   404, …). Return `Some(resp)` to answer in your own envelope if desired.

The code both bullets sit above — src/service.rs:195-207:

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // ... rendered here rather than by returning `None` only so that it, too, leaves
        // through this service's front door — the media type and the `ETag` AWS's fronting
        // layer puts on every response it serves, including one that named no operation.
        Some(front_door::served(self.entry.routing_error_response(req)))
    }

so the inline comment and the first bullet agree with the code, and the second bullet contradicts all three.

The behaviour the second bullet would undo is pinned end to end — services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/tests/all/response_front_door.rs:3-15 and :363-367:

    //! The rule under test: every response this service serves that carries a representation
    //! declares the JSON media type WITH its charset parameter ... and carries an `ETag`
    ...
            about: "a request this service claims that names no operation",
            status: 501,

(501, not the `400 InvalidAction` / `404` the second bullet names.) `src/service/front_door.rs:21-24` states the same single path: "[`served`] is that finishing step, applied once to whatever the framework rendered ... from the single response path this service owns (`super::untyped_errors::UntypedErrorOperation` and [`super::EmulatedService::override_routing_error`])".

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/service.rs and read the seam list at lines 16-53.
2. Note that `override_routing_error` is bulleted twice: at lines 34-37 ("this service renders the framework's own routing failure and then finishes it through front_door") and again at lines 46-49 ("The default returns `None`, so the entry renders the protocol-correct default").
3. Read the implementation at lines 195-207: it returns `Some(front_door::served(self.entry.routing_error_response(req)))`, so the default is NOT kept and `None` is never returned.
4. Read tests/all/response_front_door.rs:363-367: the request that names no operation is answered 501 with the front door's headers — neither the status nor the rendering the second bullet describes.
5. Observe that an editor who follows the second bullet and returns `None` to "keep the default" would drop the charset-qualified content-type and the ETag from that path and fail that test.
