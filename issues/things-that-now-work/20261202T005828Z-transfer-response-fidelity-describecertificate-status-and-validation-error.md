Issue-Source: trace-sweep-divergence
Issue-Trace: transfer-certificate-blob-preserved
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: transfer-certificate-blob-preserved transfer-execution-read-refusals
Issue-Shape-Id: com.amazonaws.transfer#TransferService
Issue-Key: transfer|DescribeCertificate|2xx->2xx|$.Certificate.Status
Issue-Key: transfer|ListExecutions|4xx->4xx|$.message
Issue-Key: transfer|DescribeExecution|4xx->4xx|$.message
Issue-Commit: dca5a4492e585e56830097b2a4552b5a089c03bd

# Transfer response fidelity: DescribeCertificate Status and validation-error message ordering diverge

> _Note: this issue was identified against the code base at commit `dca5a4492e585e56830097b2a4552b5a089c03bd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCertificate

## Description
Three net-new wire divergences in AWS Transfer Family, all of them answered responses whose BODY content is wrong (the HTTP status matches in every case). Cause 1 is a derived enum value in a read path; Causes 2 and 3 are the ordering of the clauses the shared input-validation layer emits in its "N validation errors detected" envelope. A fixer must close all THREE before submitting.

=== Cause 1 of 3: DescribeCertificate reports Status INACTIVE for a certificate that is active (fixture transfer-certificate-blob-preserved, step task#2, operation DescribeCertificate) ===
AWS: Smithy: DescribeCertificate -> DescribedCertificate.Status, target enum CertificateStatusType with values ACTIVE | PENDING_ROTATION | INACTIVE. The modeled documentation states the rule: "You can set ActiveDate and InactiveDate in the UpdateCertificate call. If you set values for these parameters, those values are used to determine whether the certificate has a status of ACTIVE or INACTIVE. If you don't set values for ActiveDate and InactiveDate, we use the NotBefore and NotAfter date as specified on the X509 certificate to determine when a certificate is active and when it is inactive." So Status is DERIVED, not stored: a certificate whose effective active window (ActiveDate/InactiveDate when supplied on ImportCertificate/UpdateCertificate, otherwise the X509 NotBefore/NotAfter) contains the current time is ACTIVE; one whose window has not begun or has already ended is INACTIVE. The recorded response for this step is HTTP 200 with $.Certificate.Status = "ACTIVE".
Emulator: HTTP 200 (status matches) but $.Certificate.Status = "INACTIVE" for the same certificate. Replay detail: "$.Certificate.Status: value_mismatch (expected 'ACTIVE', got 'INACTIVE')".
Why: Certificate.Status is the field a client gates AS2 usage on. An imported, in-window SIGNING/ENCRYPTION/TLS certificate that reports INACTIVE looks unusable: client code and AS2 connector/agreement setup that waits for or asserts ACTIVE either blocks, retries forever, or reports the certificate as expired/not-yet-valid, even though every other field of the certificate round-trips correctly. The divergence is silent (200, well-formed body), so it surfaces as a wrong decision rather than an error.
Fix: the DescribeCertificate handler / the certificate state's status derivation for the Transfer service. Status must be computed at read time from the effective active window rather than defaulted to INACTIVE or copied from an unset stored field; the same derivation should back ListCertificates and UpdateCertificate output so all three agree.
Traces: transfer-certificate-blob-preserved#task#2.

=== Cause 2 of 3: ListExecutions emits the two workflowId validation clauses in the wrong order (fixture transfer-execution-read-refusals, step task#5, operation ListExecutions) ===
AWS: Smithy: ListExecutions.WorkflowId is @required with @length(min: 19, max: 19) and @pattern "^w-([a-z0-9]{17})$". A value that violates both constraints is refused with HTTP 400 and a single message that aggregates both clauses. Recorded message: "2 validation errors detected: Value at 'workflowId' failed to satisfy constraint: Member must have length greater than or equal to 19; Value at 'workflowId' failed to satisfy constraint: Member must satisfy regular expression pattern: w-([a-z0-9]{17})". Fixed text of the template: "<N> validation errors detected: ", the per-clause prefix "Value at '<member>' failed to satisfy constraint: ", and the constraint phrases "Member must have length greater than or equal to <min>" and "Member must satisfy regular expression pattern: <pattern>", joined with "; ". Variable parts taken from the request and the model: N (the clause count), the member name as it appears on the wire (workflowId, lower-camel), the min length (19) and the pattern text. The REQUIREMENT this step pins is the clause ORDER: the length clause precedes the pattern clause for the same member.
Emulator: HTTP 400 (status matches) but the clauses are emitted in the reverse order - pattern first, then length: "2 validation errors detected: Value at 'workflowId' failed to satisfy constraint: Member must satisfy regular expression pattern: w-([a-z0-9]{17}); Value at 'workflowId' failed to satisfy constraint: Member must have length greater than or equal to 19". Replay detail: "$.message: value_mismatch".
Why: the aggregated validation message is a requirement, not cosmetic. Clients, test suites and SDK integration assertions match on the whole message string (and tooling that logs or diffs it), so a reordered message fails an exact-match assertion and makes the emulator's refusal non-reproducible against AWS even though the status and refusal decision are right.
Fix: the shared Transfer request-validation layer that builds the "N validation errors detected" envelope - the clause accumulator must emit constraints per member in AWS's order (length before pattern), not in the order the checks happen to run.
Traces: transfer-execution-read-refusals#task#5.

=== Cause 3 of 3: DescribeExecution emits the two executionId validation clauses in the wrong order (fixture transfer-execution-read-refusals, step task#6, operation DescribeExecution) ===
AWS: Smithy: DescribeExecution.ExecutionId is @required with @length(min: 36, max: 36) and @pattern "^[0-9a-fA-F]{8}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{12}$". A value violating both is refused with HTTP 400 and the aggregated message "2 validation errors detected: Value at 'executionId' failed to satisfy constraint: Member must have length greater than or equal to 36; Value at 'executionId' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-fA-F]{8}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{12}". Same template as Cause 2: the fixed text is the envelope and the two constraint phrases; the variable parts are the member name (executionId), the min length (36) and the pattern, all taken from the request and the model. Again the pinned requirement is length-clause-before-pattern-clause.
Emulator: HTTP 400 (status matches) with the clauses reversed - pattern first, then length. Replay detail: "$.message: value_mismatch".
Why: same as Cause 2 - an exact-match assertion on the refusal message fails, so client-side validation-error handling cannot be exercised faithfully. This cause confirms the ordering fault is in the shared validation envelope rather than in one operation, since it reproduces on a different operation and a different member/constraint pair.
Fix: same component as Cause 2 (the shared Transfer validation clause ordering); verify the fix on both operations, since each is a separate recorded step.
Traces: transfer-execution-read-refusals#task#6.

Note: no existing open Transfer issue covers these replay keys. The open issues "Transfer input validation, authorization and reference data diverge: ..." (20261022T202037Z) and "SendWorkflowStepState(SUCCESS) never completes a held workflow execution" (20261127T104433Z) touch Transfer validation and workflow executions respectively, but neither carries these fixture/step bindings nor these causes (accepted-when-should-refuse, and execution lifecycle state, versus message clause ORDER on refusals that already happen, and a derived certificate Status).

## Evidence
Replay of trace set simparity-wire-aws-v1 (60 fixtures, 368 steps, 364 passed, score 98.9%, emulator_up=true, bootstrap_signal=false). All three divergences are verdict=mismatch with expected_status == actual_status, i.e. the body diverges, not the status.

Cause 1 - fixture transfer-certificate-blob-preserved, step task#2, DescribeCertificate, 200 -> 200:
  expected $.Certificate.Status = "ACTIVE"
  actual   $.Certificate.Status = "INACTIVE"
  divergence_key: service=transfer|DescribeCertificate|status=200->200|keys=$.Certificate.Status
  Model: DescribedCertificate.Status : CertificateStatusType enum [ACTIVE, PENDING_ROTATION, INACTIVE], documented as derived from ActiveDate/InactiveDate, else from the X509 NotBefore/NotAfter.

Cause 2 - fixture transfer-execution-read-refusals, step task#5, ListExecutions, 400 -> 400, $.message:
  expected: "2 validation errors detected: Value at 'workflowId' failed to satisfy constraint: Member must have length greater than or equal to 19; Value at 'workflowId' failed to satisfy constraint: Member must satisfy regular expression pattern: w-([a-z0-9]{17})"
  actual:   "2 validation errors detected: Value at 'workflowId' failed to satisfy constraint: Member must satisfy regular expression pattern: w-([a-z0-9]{17}); Value at 'workflowId' failed to satisfy constraint: Member must have length greater than or equal to 19"
  Difference is ordering only: pattern clause emitted before the length clause.
  Model: ListExecutions.WorkflowId @required @length(19,19) @pattern ^w-([a-z0-9]{17})$.

Cause 3 - fixture transfer-execution-read-refusals, step task#6, DescribeExecution, 400 -> 400, $.message:
  expected: "2 validation errors detected: Value at 'executionId' failed to satisfy constraint: Member must have length greater than or equal to 36; Value at 'executionId' failed to satisfy constraint: Member must satisfy regular expression pattern: [0-9a-fA-F]{8}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{12}"
  actual:   same two clauses with the pattern clause first and the length clause second.
  Model: DescribeExecution.ExecutionId @required @length(36,36) @pattern ^[0-9a-fA-F]{8}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{4}\\-[0-9a-fA-F]{12}$; WorkflowId @required @length(19,19) @pattern ^w-([a-z0-9]{17})$.

Severity: HIGH is the bundle verdict, carried by Cause 1 (a wrong derived Status silently misleads a client's ACTIVE gate). Causes 2 and 3 are LOW/MEDIUM message-text faults on refusals that are otherwise correct.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus). 3 divergences remain, all service=transfer.
3. Cause 1: replay fixture transfer-certificate-blob-preserved, step task#2. The fixture imports a certificate (blob preserved) and then calls DescribeCertificate with the returned cert-* CertificateId. Compare $.Certificate.Status in the 200 body: recording says ACTIVE, emulator says INACTIVE.
4. Cause 2: replay fixture transfer-execution-read-refusals, step task#5. It calls ListExecutions with a WorkflowId that is both too short (< 19 chars) and not matching ^w-([a-z0-9]{17})$. Both AWS and the emulator answer 400 with a "2 validation errors detected: ..." message; diff $.message - the emulator emits the pattern clause before the length clause.
5. Cause 3: replay the same fixture, step task#6. It calls DescribeExecution with an ExecutionId that is both shorter than 36 chars and not a UUID. Again 400 on both sides; diff $.message - clause order reversed the same way.
6. After fixing, re-replay all three bindings: transfer-certificate-blob-preserved#task#2, transfer-execution-read-refusals#task#5 and transfer-execution-read-refusals#task#6.
