Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: amplifybackend.challenge-token-scoped-to-issuing-app-rejected amplifybackend.create-token-after-app-deleted-rejected amplifybackend.create-token-on-deleted-app-rejected
Issue-Shape-Id: com.amazonaws.amplifybackend#AmplifyBackend
Issue-Key: amplifybackend.challenge-token-scoped-to-issuing-app-rejected|run#8|AssertionError|assert re.fullmatch(UUID, session_id), f"SessionId is not a lowercase UUID (length {len(session_id)})"
Issue-Key: amplifybackend.create-token-after-app-deleted-rejected|_challenge#5|AssertionError|assert _SESSION_ID.fullmatch(session_id), (
Issue-Key: amplifybackend.create-token-on-deleted-app-rejected|run#9|AssertionError|assert re.fullmatch(UUID, session_id), f"SessionId is not a lowercase UUID (length {len(session_id)})"
Issue-Commit: 0e40f99f7c60001b0379bdee09a39e857ec6df32

# AmplifyBackend CreateToken mints SessionId, ChallengeCode and Ttl in forms AWS does not return (session id is '<credential-id>-<16 hex>', not a UUID)

> _Note: this issue was identified against the code base at commit `0e40f99f7c60001b0379bdee09a39e857ec6df32`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateToken

## Description
Three root causes, all in the single value-minting path behind CreateToken, and all three of the service's failing behavioral checks abort inside it. All three checks (challenge-token-scoped-to-issuing-app-rejected, create-token-after-app-deleted-rejected, create-token-on-deleted-app-rejected) stop on Cause 1, which is why the rejection/scoping behaviour each check exists to exercise (foreign-app GetToken -> ResourceNotFoundException, CreateToken/GetToken on a deleted app -> ValidationException) is never reached: the checks never get past reading CreateToken's answer. Causes 2 and 3 are the very next assertions in those same checks and are the same mint; a fixer must close all three before re-replaying, or the checks will simply fail one assertion later.

NOTE ON AN EXISTING ISSUE: open issue 20261127T105521Z-amplifybackend-token-session-responses-diverge-createtoken-field-formats.md describes the same mint from the WIRE corpus (its Cause 1), but its Issue-Trace-Ids / Issue-Key lines name only fixture amplifybackend-token-session-refusals#task#2 and no behavioral check, so a fix validated against it alone is never exercised by the three checks listed here, and these checks' own pass/fail will not be re-run. This issue carries their replay keys. (Its Cause 2 — the missing Content-Type charset and ETag envelope headers — is NOT part of this issue; no behavioral check here asserts headers.)

=== Cause 1 of 3: SessionId is not an opaque AWS-shaped unique id ===
AWS: Smithy models CreateToken as POST /backend/{AppId}/challenge, 200 -> CreateTokenResponse {AppId (jsonName appId), ChallengeCode (challengeCode), SessionId (sessionId), Ttl (ttl)}, every member a bare __string with no pattern and no length trait, so the FORMAT is recorded behavior only. SessionId is documented as 'A unique ID provided when creating a new challenge token' and the recorded value is a lowercase RFC-4122 UUID: 36 characters, 8-4-4-4-12 lowercase hex with four hyphens. SessionId is also the path segment that addresses the token afterwards (GET /backend/{AppId}/challenge/{SessionId}, POST .../remove), so its form is part of the addressing contract, not cosmetic.
Emulator: CreateToken reports a session id built from the emulator's own credential-store id plus a per-process monotonic counter — the general form '<emulator-credential-id-lowercased>-<16 hex digits of a store sequence>', 37 characters with a single hyphen (state.rs mint_session_id, format!("{}-{sequence:016x}")). The three checks report it as 'SessionId is not a lowercase UUID (length 37)' / '(37 chars, 1 hyphens)'. Two further properties of this form diverge from an opaque unique id: it embeds the literal emulator credential id (leaking the word 'emulator'), and because the sequence restarts at zero in a fresh process, the FIRST token minted after every restart gets the same address, so two distinct tokens collide. The emulator's own state code already asserts the AWS behaviour and is contradicted by the mint: 'A session id is a fresh UUID per mint' at src/state.rs:942.
Why: a client that validates the id's form (the Admin-UI sign-in flow treats it as an opaque unguessable unique id, and any client or test that parses it as a UUID) rejects a response real AWS would accept. Worse, a predictable, restart-repeating session id is a predictable ADDRESS for somebody else's one-time challenge code: GetToken resolves a live token by (AppId, SessionId), so an id derived from a visible counter makes another caller's code reachable by guessing.
Emulator: see above. Fix: CreateToken's handler and the state function it mints from — mint an opaque per-mint unique id of the form AWS returns (a fresh lowercase UUID, as the state comment already claims) instead of deriving one from a credential id and a process-local sequence.
Traces: amplifybackend.challenge-token-scoped-to-issuing-app-rejected, amplifybackend.create-token-after-app-deleted-rejected, amplifybackend.create-token-on-deleted-app-rejected (all three abort here).

=== Cause 2 of 3: ChallengeCode is not an AWS-shaped code ===
AWS: recorded behavior only — ChallengeCode is a bare __string, documented as 'One-time generated token code' with no pattern or length in the model. The recorded code, and what the checks assert, is a lowercase UUID: 36 characters, 8-4-4-4-12 lowercase hex.
Emulator: reports 20 characters drawn from the emulator credential store's 64-symbol mixed-case alphabet (CHALLENGE_CODE_CHARS = 20, src/state.rs:679) — e.g. a 20-character mixed-case string with no hyphens. Not yet reported by a check only because Cause 1 aborts one assertion earlier; the assertion that follows it is re.fullmatch on the same lowercase-UUID pattern, so this diverges for exactly the same reason.
Why: a client that parses or re-serialises the code as a UUID (and the checks' own assertion on it) fails on a value AWS would never return; the code's alphabet and length are also what a client sizes a field or a URL for.
Fix: the same mint — the challenge-code generation in src/state.rs (mint_challenge_token / CHALLENGE_CODE_CHARS) should produce the form AWS returns while remaining store-minted secret material.
Traces: amplifybackend.challenge-token-scoped-to-issuing-app-rejected, amplifybackend.create-token-on-deleted-app-rejected (the assertion immediately after Cause 1 in each).

=== Cause 3 of 3: Ttl is reported as a lifetime SPAN, not the expiry time ===
AWS: recorded behavior only — Ttl is a bare __string with no format trait, documented as 'The expiry time for the one-time generated token code'. The recorded value, and what the checks assert, is a decimal epoch-SECONDS instant strictly after the moment the token was issued (the checks assert ttl.isdigit() and int(ttl) > issue_time - 30).
Emulator: reports the token's LIFETIME in whole seconds — ChallengeToken::ttl() returns expires_at - created_at as a decimal string, which for the fixed CHALLENGE_TOKEN_TTL (300s, src/state.rs:673) is always the constant '300' regardless of when the call was made. It is digits, so the first assertion passes, but it is three orders of magnitude below any epoch second, so the 'after the issue time' assertion fails.
Why: a client that reads Ttl as the documented expiry instant and compares it to the wall clock computes an expiry in 1970, so it discards a live token immediately (or, reading the other way, never expires one). The expiry instant the emulator actually enforces internally (created_at + ttl) is never surfaced.
Fix: CreateToken's output construction and ChallengeToken::ttl() in src/state.rs — report the expiry INSTANT in the recorded form (decimal epoch seconds) rather than the span; the enforcement of expires_at is already correct and should not change. The READ path's empty Ttl is unaffected.
Traces: amplifybackend.challenge-token-scoped-to-issuing-app-rejected (the ttl assertions immediately after Causes 1-2).

## Evidence
Behavioral suite replay against the emulator built from this checkout: 15/18 passed (83.3%), 3 mismatched, 0 errored, 0 skipped; all 3 failures under service heading `### amplifybackend`. None was marked ALREADY FILED or OWNED by.

1) [mismatch] amplifybackend.challenge-token-scoped-to-issuing-app-rejected
   check_amplifybackend_challenge_token_scoped_to_issuing_app_rejected.py:74 in run
   assert re.fullmatch(UUID, session_id)
   AssertionError: SessionId is not a lowercase UUID (length 37)
   UUID = r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"
   The same check's next assertions (not reached) are: re.fullmatch(UUID, issued["ChallengeCode"]); ttl.isdigit(); int(ttl) > before - 30.

2) [mismatch] amplifybackend.create-token-after-app-deleted-rejected
   check_amplifybackend_create_token_after_app_deleted_rejected.py:70 in _challenge (called from run:30)
   AssertionError: SessionId is not a lowercase UUID (37 chars, 1 hyphens)

3) [mismatch] amplifybackend.create-token-on-deleted-app-rejected
   check_amplifybackend_create_token_on_deleted_app_rejected.py:85 in run
   AssertionError: SessionId is not a lowercase UUID (length 37)

Expected vs actual, per cause (general forms, not one run's values):
  SessionId  expected: 36 chars, lowercase hex 8-4-4-4-12, four hyphens (opaque per-mint unique id)
             actual:   37 chars, one hyphen, '<emulator-credential-id>-<16 hex sequence digits>'; the sequence starts at 0 in every fresh emulator process, so the first token after a restart repeats the previous process's address
  ChallengeCode expected: 36 chars, lowercase hex 8-4-4-4-12
             actual:   20 chars of a 64-symbol mixed-case alphabet, no hyphens
  Ttl        expected: decimal epoch seconds, an instant after the issue time
             actual:   the constant decimal lifetime in seconds ('300' for the current CHALLENGE_TOKEN_TTL), independent of when the call was made

Status codes are not at issue: CreateToken answers 200 and the body members are present and correctly named; only the minted VALUES' forms diverge, so no error code or error message is involved in this issue.

Code citations (service crate services/service-com-amazonaws-amplifybackend-amplifybackend):
  src/ops/create_token.rs:222-238 — session id minted via store.mint_session_id(&minted_credential_id); output built with challenge_code, session_id, ttl: Some(token.ttl()).
  src/state.rs:673 — CHALLENGE_TOKEN_TTL = Duration::from_secs(300).
  src/state.rs:679 — CHALLENGE_CODE_CHARS = 20 (credential-store alphabet).
  src/state.rs:735-756 — ChallengeToken::ttl() returns expires_at - created_at as_secs().to_string() (a SPAN).
  src/state.rs:759-778 — mint_challenge_token: code + the credential id that mint_session_id builds the session id from.
  src/state.rs:942 — comment 'A session id is a fresh UUID per mint', which the current mint contradicts.
  Smithy model: CreateToken POST /backend/{AppId}/challenge, 200 -> {appId, challengeCode, sessionId, ttl}, all __string with no pattern/length/format traits; GetToken GET /backend/{AppId}/challenge/{SessionId} and DeleteToken POST .../remove take SessionId as a path label.

## Steps to Reproduce
Boot the emulator from this checkout and replay the three amplifybackend behavioral checks (or do it by hand):

1. CreateApp on the amplify service to get a live app id, then call AmplifyBackend CreateToken with that AppId (POST /backend/{AppId}/challenge).
2. Inspect the 200 response body: `sessionId` comes back as '<emulator-credential-id>-<16 hex digits>' (37 chars, one hyphen) instead of a lowercase 8-4-4-4-12 UUID (Cause 1); `challengeCode` comes back as 20 mixed-case characters instead of a lowercase UUID (Cause 2); `ttl` comes back as the constant decimal lifetime '300' instead of decimal epoch seconds after the issue instant (Cause 3).
3. Restart the emulator and repeat step 1 for a new app: the session id's hex sequence restarts at zero, so the first token minted in the new process has the same address as the first token of the previous one — two distinct tokens addressable by the same (new) SessionId pattern.
4. Re-replay amplifybackend.challenge-token-scoped-to-issuing-app-rejected, amplifybackend.create-token-after-app-deleted-rejected and amplifybackend.create-token-on-deleted-app-rejected. Each aborts on the SessionId assertion today; after Cause 1 alone is fixed, check 1 and check 3 abort on the ChallengeCode assertion (Cause 2) and then on the ttl assertions (Cause 3). All three causes must be closed for these checks to go on and exercise the scoping/refusal behaviour they were written for.
