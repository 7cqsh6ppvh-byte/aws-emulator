Issue-Source: trace-sweep-divergence
Issue-Trace: transfer-certificate-blob-preserved
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: transfer-certificate-blob-preserved transfer-sftp-traj-describe-server-id-mistakes transfer-sftp-traj-update-server-logging-refusals
Issue-Shape-Id: com.amazonaws.transfer#TransferService
Issue-Key: transfer|DescribeCertificate|2xx->2xx|$.Certificate.Status
Issue-Key: transfer|DescribeServer|4xx->4xx|$.message
Issue-Key: transfer|UpdateServer|4xx->4xx|$.Message
Issue-Key: transfer|UpdateServer|4xx->4xx|$.Resource
Issue-Key: transfer|UpdateServer|4xx->4xx|$.ResourceType
Issue-Key: transfer|UpdateServer|4xx->4xx|$.__type
Issue-Commit: c3d72f5fc659db958f765a172592efae756ab403

# Transfer response fidelity diverges on three replayed steps: DescribeCertificate Status, DescribeServer validation-error order, UpdateServer unknown-server precedence

> _Note: this issue was identified against the code base at commit `c3d72f5fc659db958f765a172592efae756ab403`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCertificate

## Description
Three distinct root causes in the transfer emulator, each grounded in one replayed wire-fixture step of trace set simparity-wire-aws-v1. All three steps return the right HTTP status; the response BODY diverges.

=== Cause 1 of 3: DescribeCertificate reports Status INACTIVE for a certificate AWS reports ACTIVE ===
AWS: Smithy DescribeCertificate -> DescribeCertificateResponse.Certificate (DescribedCertificate, @required); DescribedCertificate.Status targets the enum CertificateStatusType with values ACTIVE | PENDING_ROTATION | INACTIVE. The modeled documentation states the rule: "You can set ActiveDate and InactiveDate in the UpdateCertificate call. If you set values for these parameters, those values are used to determine whether the certificate has a status of ACTIVE or INACTIVE. If you don't set values for ActiveDate and InactiveDate, we use the NotBefore and NotAfter date as specified on the X509 certificate to determine when a certificate is active and when it is inactive." So Status is a SERVICE-COMPUTED field: it is ACTIVE whenever now falls inside the effective validity window (ActiveDate/InactiveDate when supplied, otherwise the certificate's own NotBeforeDate/NotAfterDate), and INACTIVE only outside it. The recorded response for a freshly imported, currently-valid certificate carries Status 'ACTIVE' at HTTP 200.
Emulator: the same DescribeCertificate on the same imported certificate answers HTTP 200 with $.Certificate.Status = 'INACTIVE' (every other member of the described certificate matched, including the preserved certificate blob the fixture is named for). Hypothesis: the emulator stores a constant/default status instead of deriving it from the validity window, so no imported certificate is ever reported active.
Why: AS2 trading-partner workflows gate on Status — a client that imports a certificate and waits for/asserts ACTIVE before creating a profile, agreement or AS2 connector concludes the certificate is unusable and never proceeds, or fails its readiness check, where AWS hands it an immediately usable certificate.
Fix: the Status computation for described certificates — the DescribeCertificate handler/serializer and the certificate state in the transfer service crate — must derive Status from ActiveDate/InactiveDate when set, else from the X509 NotBeforeDate/NotAfterDate, rather than emitting a fixed value (ListCertificates must agree).
Traces: transfer-certificate-blob-preserved#task#2.

=== Cause 2 of 3: the two validation-constraint sentences in DescribeServer's 400 message are emitted in the wrong order ===
AWS: Smithy DescribeServer.ServerId is @required with @length min 19 / max 19 and @pattern ^s-([0-9a-f]{17})$; a malformed id is refused before any lookup with the standard AWS client-side validation envelope at HTTP 400. For an id that violates BOTH constraints at once, the recorded message is: "2 validation errors detected: Value at 'serverId' failed to satisfy constraint: Member must satisfy regular expression pattern: s-([0-9a-f]{17}); Value at 'serverId' failed to satisfy constraint: Member must have length greater than or equal to 19". Fixed text of this message class: "<N> validation errors detected: ", the per-error prefix "Value at '<member>' failed to satisfy constraint: ", and the constraint sentences "Member must satisfy regular expression pattern: <pattern>" and "Member must have length greater than or equal to <min>", joined by "; ". Variable parts taken from the request and the model: the error count N, the member name (serverId), the pattern source (s-([0-9a-f]{17})) and the length bound (19). The REQUIREMENT this step pins is the ordering: for one member, the pattern constraint sentence precedes the length constraint sentence.
Emulator: same operation, same malformed ServerId, HTTP 400 and the same two sentences, but swapped — $.message = "2 validation errors detected: Value at 'serverId' failed to satisfy constraint: Member must have length greater than or equal to 19; Value at 'serverId' failed to satisfy constraint: Member must satisfy regular expression pattern: s-([0-9a-f]{17})". The emulator evaluates/accumulates length before pattern.
Why: the validation message is a single opaque string to a client; anything that compares, snapshots, diffs or regex-anchors the whole message (SDK test fixtures, golden-file assertions, log scrapers that read the first reported constraint to tell the user what to fix) sees a different string than AWS produces for the identical request, and reports the wrong primary cause.
Fix: the input-validation layer for transfer operations — the order in which accumulated constraint violations are rendered into the "N validation errors detected" message (pattern before length for the same member) — applied uniformly, not just in the DescribeServer handler.
Traces: transfer-sftp-traj-describe-server-id-mistakes#task#3.

=== Cause 3 of 3: UpdateServer validates the logging destination before resolving ServerId, so an unknown server yields InvalidRequestException instead of ResourceNotFoundException (and drops the required Resource/ResourceType members) ===
AWS: Smithy UpdateServer takes ServerId (@required, @length 19, @pattern ^s-([0-9a-f]{17})$) plus LoggingRole/StructuredLogDestinations, and models both InvalidRequestException (client) and ResourceNotFoundException (client). ResourceNotFoundException's shape makes Message, Resource AND ResourceType all @required. The recording shows the precedence: the target server is resolved FIRST, so when the ServerId names no existing server the call is refused with error type ResourceNotFoundException, Message "Unknown server", Resource = the requested server id and ResourceType = "Server" — regardless of anything else in the request (the logging destination is never looked at). Fixed text of this message class: "Unknown server"; the variable parts are Resource (the serverId from the request) and ResourceType ("Server", the kind of resource that was not found). The recorded wire status for this error is 400 (the model's httpError for ResourceNotFoundException is 404; the emulator also answered 400, so the status itself did not diverge here and is not what this cause asks to change).
Emulator: the same UpdateServer answers HTTP 400 with $.__type = 'InvalidRequestException' and $.Message = 'Unable to create logging. Log destination <log-group-arn> was not found' (the ARN is the per-run log-group value from the request, not part of the requirement), and omits $.Resource and $.ResourceType entirely. So it validates the logging destination ahead of the server lookup and reports the wrong error class with a body missing two required members.
Why: a client branches on the error class — ResourceNotFoundException means the server is gone (stop, re-create or fail the plan) while InvalidRequestException means the request payload is bad (fix the logging arguments and retry). It gets pointed at the wrong input, retries forever against a server that does not exist, and any handler that reads the required Resource/ResourceType members to report WHICH resource was missing raises on their absence.
Fix: error precedence and error shaping in the UpdateServer handler of the transfer crate — resolve ServerId against server state before validating LoggingRole/StructuredLogDestinations, and render ResourceNotFoundException with all three required members (Message/Resource/ResourceType) from the shared error serializer; keep the same precedence in the other ServerId-keyed write operations.
Traces: transfer-sftp-traj-update-server-logging-refusals#task#4.

Note: the open transfer issues 20261022T202037Z-transfer-input-validation-authorization-and-reference-data-diverge.md, 20261026T022407Z-transfer-host-key-and-web-app-planes-still.md and 20261117T194758Z-transfer-sftp-data-plane-is-unreachable-no-address.md cover different operations (connector/user/webapp validation, host-key import, the SFTP data-plane listener) and none of them owns any of the three causes above; the replay reported no owning issue for these steps.

## Evidence
Replay of trace set simparity-wire-aws-v1 (60 fixtures, 368 steps, 364 passed, 4 mismatched in 3 clusters — all transfer).

Cause 1 — fixture transfer-certificate-blob-preserved step task#2, DescribeCertificate: expected HTTP 200 with $.Certificate.Status = 'ACTIVE'; actual HTTP 200 with $.Certificate.Status = 'INACTIVE' (detail: "$.Certificate.Status: value_mismatch (expected 'ACTIVE', got 'INACTIVE')"). Divergence key service=transfer|DescribeCertificate|status=200->200|keys=$.Certificate.Status.

Cause 2 — fixture transfer-sftp-traj-describe-server-id-mistakes step task#3, DescribeServer: expected HTTP 400 $.message = "2 validation errors detected: Value at 'serverId' failed to satisfy constraint: Member must satisfy regular expression pattern: s-([0-9a-f]{17}); Value at 'serverId' failed to satisfy constraint: Member must have length greater than or equal to 19"; actual HTTP 400 $.message = "2 validation errors detected: Value at 'serverId' failed to satisfy constraint: Member must have length greater than or equal to 19; Value at 'serverId' failed to satisfy constraint: Member must satisfy regular expression pattern: s-([0-9a-f]{17})" — same two sentences, reversed. Divergence key service=transfer|DescribeServer|status=400->400|keys=$.message.

Cause 3 — fixture transfer-sftp-traj-update-server-logging-refusals step task#4, UpdateServer: expected HTTP 400 with $.__type = 'ResourceNotFoundException', $.Message = 'Unknown server', $.Resource = the requested server id (recorded value 's-5f3a9c2e0d1b7a6c4'), $.ResourceType = 'Server'; actual HTTP 400 with $.__type = 'InvalidRequestException', $.Message = 'Unable to create logging. Log destination arn:aws:logs:us-west-2:000000000000:log-group:/sim2real-probe/sftp-5f3a9c2e/transfer:* was not found', and $.Resource / $.ResourceType missing (None). Divergence key service=transfer|UpdateServer|status=400->400|keys=$.Message,$.Resource,$.ResourceType,$.__type.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture transfer-certificate-blob-preserved, step task#2 — or by hand: transfer.import_certificate(Usage='SIGNING', Certificate=<currently-valid PEM>) and then transfer.describe_certificate(CertificateId=<returned id>); inspect ['Certificate']['Status'] — it is 'INACTIVE' where AWS computes 'ACTIVE' from the validity window.
3. Cause 2: replay fixture transfer-sftp-traj-describe-server-id-mistakes, step task#3 — or by hand: transfer.describe_server(ServerId='s-bogus') (an id that is both too short and non-matching) and compare the full 400 message string; the pattern sentence must come before the length sentence.
4. Cause 3: replay fixture transfer-sftp-traj-update-server-logging-refusals, step task#4 — or by hand: transfer.update_server(ServerId='s-' + '0'*17 (no such server), LoggingRole=<role arn>, StructuredLogDestinations=[<non-existent log-group arn>]); expect ResourceNotFoundException with Message 'Unknown server', Resource=<that server id>, ResourceType='Server'; observe InvalidRequestException about the log destination with no Resource/ResourceType.
