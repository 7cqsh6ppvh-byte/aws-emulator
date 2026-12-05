Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 7d9aa8c1f921038cb111bb729e5d37e936f92995

# The SCEP plane reports an unavailable connector store as 502 "CA unavailable", contradicting that status constant's own doc and the 500 every modelled handler answers the same fault with

_Filed: 2026-12-05T15:05:37Z_
_Operation: GetConnector | Class: error-response_

> _Note: this issue was identified against the code base at commit `7d9aa8c1f921038cb111bb729e5d37e936f92995`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ScepDataPlane::serve` answers a request it cannot reach the per-service store for with `CA_UNAVAILABLE_STATUS` (502). That constant's own doc defines what the status means: it is for "a connector whose private CA cannot be read ... the plane reached Amazon Web Services Private CA and has no certificate to present". On the store-unavailable path the plane has not reached Private CA at all and has not even looked at a connector — it failed before any lookup — so the status it answers states a cause that did not occur.

The same fault, in the same crate, is classified one way by all twelve modelled handlers and another way here: each handler's `store_unavailable()` answers the modelled `InternalServerException` (HTTP 500, a server fault), while this path answers 502, a gateway/upstream class that points a reader at Private CA. A client or operator debugging a 502 from the SCEP endpoint is told the connector's CA is unreadable when the actual cause is this service's own store.

## Evidence

What the constant is defined to mean — `services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/service/scep.rs:97-99`:
```
/// What a connector whose private CA cannot be read is answered with: the plane reached
/// Amazon Web Services Private CA and has no certificate to present.
const CA_UNAVAILABLE_STATUS: u16 = 502;
```

What the code under it does with a store fault, before any connector or CA is read — `src/service/scep.rs:166-172`:
```
        let serving = {
            let Some(store) = state::service_state(&*self.engine) else {
                return refused(
                    CA_UNAVAILABLE_STATUS,
                    "The Connector for SCEP connector store is unavailable.",
                );
            };
```

How every modelled operation of this same crate classifies that identical fault — `src/ops/get_connector.rs:189-196`:
```
/// The store is unreachable — a server-side fault, which this operation models as
/// `InternalServerException` (HTTP 500). Never answered by constructing a private engine.
fn store_unavailable() -> GetConnectorError {
    GetConnectorErrorModeled::InternalServerException(InternalServerException {
        message: "the Connector for SCEP connector store is unavailable".to_string(),
    })
    .into()
}
```
and the same twelve-times-over wording in `src/ops/create_connector.rs:546-553`, `src/ops/create_challenge.rs:385-392`, `src/ops/list_connectors.rs:212-219`, `src/ops/tag_resource.rs:325-332`, etc. — the message string is even the same sentence, so the two sides are demonstrably the same cause given two different status classes.

The genuine CA-unavailable uses of the constant, for contrast — `src/service/scep.rs:238-243` and `src/service/scep.rs:249-255`, both reached only after `super::private_ca::client(...).get_certificate_authority_certificate().send().await` answered.

Test coverage: no suite exercises an engine without this service's state (`tests/all/harness.rs:95-103` always registers the service on a fresh `InMemoryEngine`), so nothing pins the 502 and nothing would change for any existing test.

## Steps to Reproduce

1. Read src/service/scep.rs:97-99 — CA_UNAVAILABLE_STATUS is documented as the answer for "a connector whose private CA cannot be read ... the plane reached Amazon Web Services Private CA and has no certificate to present".
2. Read src/service/scep.rs:166-172 — the same constant is returned when state::service_state(&*self.engine) is None, i.e. before any connector is resolved and before Private CA is contacted at all.
3. Compare with src/ops/get_connector.rs:189-196 (and the identical helper in the other eleven handlers): the same condition, with the same message sentence, is the modelled InternalServerException / HTTP 500.
4. Mount the service on an engine whose per-service state cannot be reached and issue GET <Endpoint>?operation=GetCACert: observed 502 with "The Connector for SCEP connector store is unavailable."; expected the server-fault class this crate uses everywhere else for that cause (HTTP 500), since the plane reached no private CA.
