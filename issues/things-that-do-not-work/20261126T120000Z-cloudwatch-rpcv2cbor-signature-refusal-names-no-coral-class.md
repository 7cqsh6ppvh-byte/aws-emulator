Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals|_coral_code#61|AssertionError|assert isinstance(etype, str) and etype.startswith(_CORAL), (

# cloudwatch: on the rpc-v2-cbor route a request whose SigV4 signature does not verify is answered a bare `SignatureDoesNotMatch` instead of a coral service-namespaced class

> _Note: filed while fixing 20261126T041316Z-cloudwatch-2-net-new-causes-the-pattern-validationexception.md. With the type-mismatch leg of this check served (a CBOR item no modelled member reads is now `com.amazon.coral.service#SerializationException`), the same check reaches this later leg and fails on it. It is a different cause — the emulator's request-authentication layer rather than that route's reading or weighing layer — so it is filed on its own rather than bundled into that fix._

## Operation
Any operation on the `rpcv2Cbor` route (the check tampers the signature of a `POST /service/GraniteServiceVersion20100801/operation/<Operation>` call).

## Description
AWS: this service's model binds `rpcv2Cbor` beside `awsJson1_0` and `awsQuery`, and a failure a client reads off that route is a CBOR map whose `__type` names the class in full. A refusal made by the framework IN FRONT of the service — one that belongs to no shape of the API model — is named in the coral SERVICE package, exactly as the adjacent legs of this same check already are: an operation the service does not have is `com.amazon.coral.service#UnknownOperationException`, and a body the route cannot read is `com.amazon.coral.service#SerializationException`. A request whose SigV4 signature does not verify is refused by that same framework, before any operation of the service is named, so the class a client resolves it to is in that same package; the check asserts only that the name is `com.amazon.coral.service#`-namespaced.

Emulator: the answer carries `__type` = `SignatureDoesNotMatch` — a bare local name in no package at all, so an SDK resolves it to no exception class and a client that discriminates on `__type` cannot classify the refusal. The status and the refusal itself are not what diverges.

Why: `__type` is the whole discriminator of this wire. A bare local name resolves to nothing, which is the same defect the resolved issue above fixed for the two protocol-level classes already named in full (`src/service/cbor_error_envelope.rs`, `PROTOCOL_LEVEL_CLASSES`) — the authentication refusal is the one protocol-level class of this route still outside that naming.

Fix: name the authentication refusal of this route the way the route names every other protocol-level class. The refusal is built by the layer in front of the service, so the seam is the cloudwatch crate's own protocol/envelope layer, which already completes the class of every other answer on that route (`src/service/cbor_error_envelope.rs` and `src/service/request_protocol.rs`); `services/common/src/authentication_refusal.rs` is where the shared wording of such a refusal lives. The class a tampered signature earns should come from a recording rather than be guessed: AWS's common-error vocabulary for a signature that does not verify is `InvalidSignatureException` on the binary protocols and `SignatureDoesNotMatch` on the query wire, and only this route's answer is in question here.

Traces: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals.

## Evidence
AssertionError: tampered SigV4 signature: error `__type` was `'SignatureDoesNotMatch'`, expected a `'com.amazon.coral.service#'`-namespaced name.

## Steps to Reproduce
1. Send a sigv4-signed (signing name `monitoring`) `POST /service/GraniteServiceVersion20100801/operation/PutMetricData` with `smithy-protocol: rpc-v2-cbor`, `content-type: application/cbor` and a well-formed CBOR body.
2. Change one character of the `Signature=` value in the `Authorization` header so the signature no longer verifies.
3. Decode the CBOR response: its `__type` is `SignatureDoesNotMatch`, where the adjacent framing refusals of the same route answer `com.amazon.coral.service#…`.
