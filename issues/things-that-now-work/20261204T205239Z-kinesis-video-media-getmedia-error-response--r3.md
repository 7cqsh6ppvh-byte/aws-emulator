Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261

# GetMedia answers a missing media store with 501 NotImplemented ("scaffolded but not implemented"), the one status this crate says no endpoint of this family answers — the sibling route answers 500 InternalFailure for the same condition

_Filed: 2026-12-04T20:52:39Z_
_Operation: GetMedia | Class: error-response_

> _Note: this issue was identified against the code base at commit `35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetMedia` is implemented, but its first branch — the engine carrying no store for this service — returns the SCAFFOLD signal, `crate::scaffolded::Scaffolded::not_implemented("GetMedia")`. That renders as HTTP 501 with the wire code `NotImplemented` and the message "operation GetMedia is scaffolded but not implemented in this emulator", i.e. the handler claims nobody has written it, for a condition that is in fact an assembly failure of the emulator.

Three statements in THIS crate contradict that branch:

1. `src/service.rs` overrides the framework's routing-error rendering precisely because "The framework's `rest` default (`501 NotImplemented`) is a status no endpoint of this family answers" — yet the operation this same service mounts answers 501 on that path.
2. The sibling route of this same endpoint, `POST /putMedia` in the same crate, meets the SAME condition (`state::service_state(..)` answering `None`) and answers it with 500 `InternalFailure` "The media store is unavailable.", with a doc stating why: "Neither is a limit the producer reached and neither is a fault in its request, so this is the emulator's own internal failure". The two routes of one endpoint therefore answer one condition with two different statuses and two different codes, and the read route is the one that mislabels it.
3. `src/scaffolded.rs` states the semantics the branch violates: a 501 "says 'nobody has written this yet', which is a different claim and is counted as one".

The handler's own comment on the branch ("There is no modelled server fault to answer with, and inventing a client error would blame the caller") is what admits the gap: the crate does have an answer for exactly this condition — a 5xx internal failure stated once by the sibling route — and using it invents no client error. Nothing here asks for a new constant or a new rule: the rule already exists in `put_media::store_unavailable`.

No test pins the 501 branch (nothing in `tests/all` mentions 501, `NotImplemented` or `not_implemented`), so no existing expectation depends on it.

## Evidence

The branch, in the IMPLEMENTED handler — services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/src/ops/get_media.rs:710-716:

        let Some(state) = crate::state::service_state(&*self.engine) else {
            // Unreachable in this emulator: the router builds one `InMemoryEngine` and
            // hands it to every service. There is no modelled server fault to answer
            // with, and inventing a client error would blame the caller for an
            // emulator that was assembled without this service's store.
            return Err(crate::scaffolded::Scaffolded::not_implemented("GetMedia"));
        };

What that renders as — src/scaffolded.rs:357-372 and src/scaffolded.rs:93-99:

            Self::NotImplemented(_) => "NotImplemented",
    ...
            Self::NotImplemented(_) => 501,
    ...
            message: format!(
                "operation {operation} is scaffolded but not implemented in this emulator"
            ),

The same crate's statement that this status is not one this family answers — src/service.rs:282-287:

        // And every other request this service claimed and could name no modelled
        // operation for — one of its routes under a method its model does not bind — is
        // the same unroutable request, answered in the same envelope. The framework's
        // `rest` default (`501 NotImplemented`) is a status no endpoint of this family
        // answers.

The SIBLING route of this same endpoint, same condition, same crate — src/service/put_media.rs:316-322 and src/service/put_media.rs:661-673:

        let Some(store) = state::service_state(&*self.engine) else {
            // Unreachable in this emulator: the router builds one engine and hands it to
            // every service. Reported as a failure of this emulator rather than as a
            // success, so a producer never reads an empty acknowledgement stream as "the
            // service took nothing because you sent nothing".
            return store_unavailable().response();
        };
    ...
    /// The refusal of a request this plane could not even begin to serve: the store this
    /// emulator was assembled without, or a container read the runtime did not finish.
    ///
    /// Neither is a limit the producer reached and neither is a fault in its request, so this
    /// is the emulator's own internal failure rather than a throttle: a retry of a throttle
    /// would be a retry of something that will never clear.
    fn store_unavailable() -> Refusal {
        Refusal {
            status: 500,
            code: INTERNAL_FAILURE,
            message: "The media store is unavailable.".to_string(),
        }
    }

And the semantics the scaffold signal carries, which an implemented operation must not claim — src/scaffolded.rs:277-281:

    /// Reach for this when the request is wrong in a way the model cannot express,
    /// so the boundary validator passed it: ... Answer it INSTEAD of `not_implemented` — a 501 says "nobody has
    /// written this yet", which is a different claim and is counted as one.

Test coverage: grepping the whole crate for `501|NotImplemented|not_implemented|InternalFailure|store is unavailable` finds the strings only in README.md, service.rs's comment, put_media.rs's 500 refusal, this get_media.rs line and scaffolded.rs itself — no test in `tests/all` asserts the 501 for this branch.

## Steps to Reproduce

1. Read src/ops/get_media.rs:710-716: the implemented `GetMedia::handle` returns `Scaffolded::not_implemented("GetMedia")` when `crate::state::service_state` answers `None`.
2. Read src/scaffolded.rs:357-372: that variant renders HTTP 501 with the wire code `NotImplemented`, and src/scaffolded.rs:93-99: its message says the operation "is scaffolded but not implemented in this emulator".
3. Read src/service/put_media.rs:316-322 and 661-673: the sibling route of this same media endpoint answers the identical missing-store condition with 500 `InternalFailure` "The media store is unavailable."
4. Read src/service.rs:282-287: this crate states that `501 NotImplemented` "is a status no endpoint of this family answers", and overrides the framework default for that reason.
5. Mount the service on an engine that carries no store for this service (the condition the branch guards) and POST /getMedia: the read route answers 501 `NotImplemented` while POST /putMedia on the same endpoint answers 500 `InternalFailure`.
