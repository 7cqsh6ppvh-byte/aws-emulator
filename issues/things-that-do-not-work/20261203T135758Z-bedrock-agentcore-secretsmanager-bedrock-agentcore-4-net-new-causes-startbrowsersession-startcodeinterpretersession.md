Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore__secretsmanager.browser-session-expired-certificate-secret-rejected bedrock-agentcore__secretsmanager.browser-session-non-pem-second-certificate-secret-rejected bedrock-agentcore__secretsmanager.browser-session-proxy-secret-without-password-rejected bedrock-agentcore__secretsmanager.code-interpreter-session-not-yet-valid-certificate-rejected
Issue-Key: bedrock-agentcore__secretsmanager.browser-session-expired-certificate-secret-rejected|run#14|AssertionError|assert (code, wording) == (
Issue-Key: bedrock-agentcore__secretsmanager.browser-session-non-pem-second-certificate-secret-rejected|run#15|AssertionError|assert message.startswith(head) and message.endswith(tail), (
Issue-Key: bedrock-agentcore__secretsmanager.browser-session-proxy-secret-without-password-rejected|run#12|AssertionError|assert answer == (
Issue-Key: bedrock-agentcore__secretsmanager.code-interpreter-session-not-yet-valid-certificate-rejected|run#15|AssertionError|assert (code, wording) == (
Issue-Commit: ea996eb8b374c09abecbc74cf0c4b4e68ff15053

# bedrock-agentcore: 4 net-new causes — StartBrowserSession/StartCodeInterpreterSession certificate and proxy-secret refusals are emulator-authored instead of AWS's ValidationException wording

> _Note: this issue was identified against the code base at commit `ea996eb8b374c09abecbc74cf0c4b4e68ff15053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBrowserSession

## Description
StartBrowserSession and StartCodeInterpreterSession read tool-session material out of Secrets Manager (a root CA PEM named by certificates[].location.secretsManager.secretArn, and the proxy basicAuth credentials JSON named by proxyConfiguration.proxies[].externalProxy.credentials.basicAuth.secretArn). The emulator refuses the same request classes AWS refuses, with the same code (ValidationException, HTTP 400), but every refusal message is emulator-authored: it uses its own sentence, drops the fixed AWS preamble, and drops the certificate instant AWS quotes. A refusal message is part of the contract, so each validation branch below is its own defect. 4 net-new causes.

Cause 1 of 4: StartBrowserSession — certificate secret holding a CA past its notAfter.
AWS: Smithy: StartBrowserSession (PUT /browsers/{browserIdentifier}/sessions/start) models ValidationException (client, httpError 400); the message text is recorded behavior only. The recording shows HTTP 400 ValidationException with the message built from the fixed text "Failed to set up certificate. Validate your certificate config: Certificate has expired on: " + the CA's notAfter rendered as %Y-%m-%dT%H:%M:%SZ + ". Renew your certificate and retry: " + the secret ARN from the request. Fixed text = everything but the timestamp and the ARN; variable parts = the expired certificate's notAfter (from the stored PEM) and the secretArn the request named.
Emulator: answers ValidationException with "Certificate is expired for secret <secretArn>" — the preamble, the quoted notAfter instant and the trailing "Renew your certificate and retry:" clause are all absent.
Why: a client (or operator runbook) that matches on AWS's wording, or that parses the quoted notAfter to decide whether to renew, sees an unrecognised message and cannot tell which certificate date caused the refusal.
Traces: bedrock-agentcore__secretsmanager.browser-session-expired-certificate-secret-rejected.

Cause 2 of 4: StartBrowserSession — a certificate entry whose secret does not hold a PEM X.509 certificate.
AWS: Smithy: StartBrowserSession models ValidationException (400); message is recorded behavior only. The recording shows the message starting with the fixed text "Failed to set up certificate. Validate your certificate config: Certificate content is not valid PEM/X.509 format: ", then the offending secret's ARN, then the fixed tail ". Check your certificate format in Secrets Manager." Only the offending entry's ARN appears; a sibling entry whose secret holds a valid CA is not named.
Emulator: answers ValidationException with "Certificate is not a PEM-encoded X.509 certificate for secret <secretArn>" — neither the AWS preamble nor the "Check your certificate format in Secrets Manager." tail is produced.
Why: the client cannot distinguish a format problem from a validity-window problem by message class, and wording-based handling breaks.
Traces: bedrock-agentcore__secretsmanager.browser-session-non-pem-second-certificate-secret-rejected.

Cause 3 of 4: StartBrowserSession — proxy basicAuth secret whose JSON lacks the password field.
AWS: Smithy: StartBrowserSession models ValidationException (400); message is recorded behavior only. The recording shows the message is the fixed text "Failed to set up browser proxy: Field 'password' is missing or empty in secret" — the whole message is fixed text, with the missing field name ('password') the only variable part, and the secret ARN is NOT appended.
Emulator: answers ValidationException with "Proxy credentials must be a JSON object with username and password string fields for secret <secretArn>" — a different sentence, naming no specific missing field and appending an ARN AWS does not include.
Why: a client cannot learn from the message which field of the credentials secret it must add, and the extra ARN makes the message unmatchable against AWS's fixed string.
Traces: bedrock-agentcore__secretsmanager.browser-session-proxy-secret-without-password-rejected.

Cause 4 of 4: StartCodeInterpreterSession — certificate secret holding a CA whose notBefore is in the future.
AWS: Smithy: StartCodeInterpreterSession (PUT /code-interpreters/{codeInterpreterIdentifier}/sessions/start) models ValidationException (client, httpError 400); message is recorded behavior only. The recording shows the message built from the fixed text "Failed to set up certificate. Validate your certificate config: Certificate is not yet valid. Valid from: " + the CA's notBefore rendered as %Y-%m-%dT%H:%M:%SZ + ". Certificate: " + the secret ARN from the request. Fixed text = everything but the timestamp and the ARN.
Emulator: answers ValidationException with "Certificate is not yet valid for secret <secretArn>" — the preamble, the quoted notBefore and the "Certificate:" clause are absent.
Why: the caller is told the CA is not yet valid but not from when, so it cannot schedule a retry, and wording-based handling breaks.
Traces: bedrock-agentcore__secretsmanager.code-interpreter-session-not-yet-valid-certificate-rejected.

Fix: the certificate-material and proxy-credential validation in the bedrock-agentcore StartBrowserSession and StartCodeInterpreterSession handlers — the branch that fetches the Secrets Manager payload and validates it must emit AWS's ValidationException message templates (fixed preamble/tail plus the certificate's notBefore/notAfter instant and the request's secretArn where AWS includes them). The accept/reject decisions, the error code and the 400 status are already right in all four branches; only the rendered messages diverge, so this is message construction, not state. Note the existing open issue 20261127T220709Z-bedrock-agentcore-response-bodies-diverge-evaluate-results-browser.md covers browser-session viewPort response bodies — it does not cover these refusal messages.

## Evidence
Replayed checks, all four under service heading `bedrock-agentcore__secretsmanager`, all [mismatch]:

1) browser-session-expired-certificate-secret-rejected
   Expected (AWS): code ValidationException, message "Failed to set up certificate. Validate your certificate config: Certificate has expired on: <notAfter as %Y-%m-%dT%H:%M:%SZ>. Renew your certificate and retry: <secretArn>"
   Actual (emulator): ValidationException, "Certificate is expired for secret <secretArn>"
   Harness: AssertionError: an expired CA answered 'ValidationException' 'Certificate is expired for secret arn:aws:secretsmanager:...:secret:sim2real-xsvc-brexp-...'

2) browser-session-non-pem-second-certificate-secret-rejected
   Expected (AWS): ValidationException, message starts "Failed to set up certificate. Validate your certificate config: Certificate content is not valid PEM/X.509 format: " and ends ". Check your certificate format in Secrets Manager.", naming only the non-PEM entry's ARN
   Actual (emulator): ValidationException, "Certificate is not a PEM-encoded X.509 certificate for secret <secretArn>"
   Harness: AssertionError: a non-PEM second entry answered '...'; expected the PEM/X.509 format wording

3) browser-session-proxy-secret-without-password-rejected
   Expected (AWS): ('ValidationException', "Failed to set up browser proxy: Field 'password' is missing or empty in secret")
   Actual (emulator): ('ValidationException', 'Proxy credentials must be a JSON object with username and password string fields for secret <secretArn>')

4) code-interpreter-session-not-yet-valid-certificate-rejected
   Expected (AWS): ValidationException, message "Failed to set up certificate. Validate your certificate config: Certificate is not yet valid. Valid from: <notBefore as %Y-%m-%dT%H:%M:%SZ>. Certificate: <secretArn>"
   Actual (emulator): ValidationException, "Certificate is not yet valid for secret <secretArn>"
   Harness: AssertionError: a CA whose notBefore lies ahead answered 'ValidationException' 'Certificate is not yet valid for secret arn:aws:secretsmanager:...:secret:sim2real-xsvc-cinyv-early-...'

The ARNs, names and instants above are per-run values that fill the templates; the requirement is the fixed text plus the request/state-derived parts named in the description. In all four cases the HTTP status (400) and the error code (ValidationException) already match, and the subsequent repair legs (PutSecretValue with valid material, then the identical request) were not reached because the message assertion failed first.

## Steps to Reproduce
Cause 1: CreateSecret whose SecretString is a self-signed CA PEM whose notAfter is in the past; call bedrock-agentcore StartBrowserSession(browserIdentifier="aws.browser.v1", name=..., sessionTimeoutSeconds=600, certificates=[{location:{secretsManager:{secretArn: <that ARN>}}}]). Compare the ValidationException message with AWS's "Failed to set up certificate. Validate your certificate config: Certificate has expired on: <notAfter>. Renew your certificate and retry: <secretArn>".

Cause 2: create three secrets — a valid CA PEM, plain non-PEM text, another valid CA PEM. StartBrowserSession with certificates naming the first and the non-PEM secret. Compare the message with the "Certificate content is not valid PEM/X.509 format: <arn>. Check your certificate format in Secrets Manager." wording.

Cause 3: create a secret whose SecretString is {"username":"proxy.user"} (no password). StartBrowserSession with proxyConfiguration.proxies[0].externalProxy.credentials.basicAuth.secretArn = that ARN. Compare the message with "Failed to set up browser proxy: Field 'password' is missing or empty in secret".

Cause 4: create a secret whose SecretString is a self-signed CA PEM whose notBefore is 3 days ahead; call StartCodeInterpreterSession(codeInterpreterIdentifier="aws.codeinterpreter.v1", name=..., sessionTimeoutSeconds=600, certificates=[{location:{secretsManager:{secretArn: <that ARN>}}}]). Compare the message with "Failed to set up certificate. Validate your certificate config: Certificate is not yet valid. Valid from: <notBefore>. Certificate: <secretArn>".
