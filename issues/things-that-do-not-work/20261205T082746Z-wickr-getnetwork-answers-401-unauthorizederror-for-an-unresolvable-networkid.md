Issue-Source: trace-sweep-divergence
Issue-Trace: wickr-network-create-and-validation
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wickr-network-create-and-validation
Issue-Shape-Id: com.amazonaws.wickr#WickrAdminApi
Issue-Key: wickr|GetNetwork|4xx->4xx|status
Issue-Commit: 339525fde50f5f62094ff122ef6e6652afa692c4

# GetNetwork answers 401 UnauthorizedError for an unresolvable networkId instead of 403 ForbiddenError

> _Note: this issue was identified against the code base at commit `339525fde50f5f62094ff122ef6e6652afa692c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetNetwork

## Description
Cause 1 of 1: a GetNetwork request whose `networkId` the store cannot place as a network of the caller's account is refused in the AUTHENTICATION class (HTTP 401 / UnauthorizedError) where the recorded wire refuses it in the PERMISSION class (HTTP 403 / ForbiddenError). Fixture wickr-network-create-and-validation, step task#3.

AWS: the Wickr admin API models both refusals for GetNetwork and distinguishes them by class. Smithy (services/service-com-amazonaws-wickr-wickradminapi/smithy-model/com-amazonaws-wickr-wickradminapi.json): GetNetwork GET /networks/{networkId}, errors include ForbiddenError (httpError 403) — "Access to the requested resource is forbidden. This error occurs when the authenticated user does not have the necessary permissions to perform the requested operation, even though they are authenticated." — and UnauthorizedError (httpError 401) — "The request was not authenticated or the authentication credentials were invalid... the request lacks valid authentication credentials or the credentials have expired." The recorded response for this step is HTTP 403, i.e. the service resolves ownership of the path label and, when the id is not one these credentials may be shown, denies it as a PERMISSION failure — the request itself is authenticated. The accompanying message is the fixed sentence this API denies an unshowable networkId with (recorded behavior only for the exact text; the emulator already holds it as `ACCESS_DENIED_MESSAGE` = "Access Denied"): the sentence is entirely fixed text, carrying no variable part — it names neither the member `networkId` nor the submitted id, so the refusal discloses nothing about whether a network with that id exists.

Emulator: returns HTTP 401 with the UnauthorizedError shape (message "Access Denied") for the same request. The classification is deliberate in the handler: ops/get_network.rs maps `crate::state::NetworkAccess::Unplaceable` to `GetNetworkErrorModeled::UnauthorizedError`, while `NetworkAccess::Deleted` maps to ForbiddenError. The replay reports `status: expected 403, got 401` with only the status key diverging, so the body text is already right and only the error class/status is wrong.

Why: a client cannot tell a permission problem from a credential problem. 401 is the signal SDKs and proxies use to refresh or re-acquire credentials and retry, so a caller probing a networkId it does not own sends its whole credential-refresh path instead of surfacing an access-denied error; error-type dispatch on the modeled union (`catch ForbiddenError`) also never fires, and retry/backoff decisions keyed on the error class go the wrong way.

Fix: the GetNetwork handler's refusal classification (services/service-com-amazonaws-wickr-wickradminapi/src/ops/get_network.rs, the `NetworkAccess::Unplaceable` arm and the module doc that states the three-way rule) — an id this store cannot place as a network of this account belongs to the same PERMISSION class as a deleted one, i.e. ForbiddenError (403) carrying the same fixed `ACCESS_DENIED_MESSAGE` text. Any other operation in this crate that resolves a `networkId` through `crate::state::ServiceState::network_access` should take the same classification so the service does not answer two classes for one condition.

Traces: wickr-network-create-and-validation#task#3 (GetNetwork, expected 403, got 401).

## Evidence
Replay of fixture `wickr-network-create-and-validation`, step `task#3` (operation GetNetwork, verdict mismatch, divergence_key `service=wickr|GetNetwork|status=403->401|keys=status`):
  expected_status: 403 (modeled ForbiddenError, message is the fixed sentence "Access Denied" — all fixed text, no part taken from the request)
  actual_status:   401 (modeled UnauthorizedError, message "Access Denied")
  detail:          "status: expected 403, got 401"
Only the status/error class diverges; the message text already matches.
Source of the wrong class: services/service-com-amazonaws-wickr-wickradminapi/src/ops/get_network.rs lines 223-236 return `UnauthorizedError` for `NetworkAccess::Unplaceable`; state.rs `network_access` returns `Unplaceable` for any id not in `networks` and not in `deleted_networks`.
Model support: GetNetwork errors list both ForbiddenError (403, "does not have the necessary permissions... even though they are authenticated") and UnauthorizedError (401, "request was not authenticated or the authentication credentials were invalid").

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (`replay_wire_corpus`).
2. Fixture `wickr-network-create-and-validation`, step `task#3`: issue `GET /networks/{networkId}` (GetNetwork) for a well-formed 8-digit `networkId` that no network of the caller's account holds and that was never created/deleted in this store.
3. Observe the response status is 401 with the UnauthorizedError shape; the recorded AWS response is 403 with the ForbiddenError shape and the same fixed "Access Denied" message.
