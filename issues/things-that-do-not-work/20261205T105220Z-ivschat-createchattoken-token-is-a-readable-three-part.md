Issue-Source: trace-sweep-divergence
Issue-Trace: ivschat-chat-token-and-messaging
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ivschat-chat-token-and-messaging
Issue-Shape-Id: com.amazonaws.ivschat#AmazonInteractiveVideoServiceChat
Issue-Key: ivschat|CreateChatToken|2xx->2xx|$.token
Issue-Commit: 1bf6ff2500853f4c0f422c5fa6e11f05b480f529

# ivschat CreateChatToken token is a readable three-part JWT, not the opaque encrypted value AWS issues

> _Note: this issue was identified against the code base at commit `1bf6ff2500853f4c0f422c5fa6e11f05b480f529`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateChatToken

## Description
One cause, in what CreateChatToken puts in the `token` member of its 200 response: the emulator renders the value as a JSON Web Token in compact serialization, and that value fails the shape assertion the corpus carries for the recorded AWS `token`.

Cause 1 of 1: CreateChatToken's `token` has the wrong FORM — a '.'-separated, partly plaintext JWT rather than a single opaque sealed blob.

AWS: recorded behavior only for the value's form. The Smithy model (com.amazonaws.ivschat#CreateChatToken, output member `token` -> com.amazonaws.ivschat#ChatToken) says only that the member is a `@sensitive` string with NO @length and NO @pattern, so the model pins no syntax; the status is the modeled defaulted 200 (`@http` POST /CreateChatToken, codeDefaulted) and the operation's documentation states what the value IS: CreateChatToken "creates an encrypted token", `token` is documented "The issued client token, encrypted", and "Encryption keys are owned by Amazon IVS Chat and never used directly by your application". The recorded AWS response accordingly asserts `token` by SHAPE rather than literally (the corpus reports the expectation as '<shaped-not-asserted>', because the concrete value is per-run material no emulator can reproduce), and the shape AWS's recorded value has is a single opaque, high-entropy encrypted run with no client-readable structure and no part separators — nothing in it decodes to a readable document. No status or error code is involved: both sides answer 200 and every other member of the response matches.

Emulator: the emulator answers 200 but the `token` it returns is the compact serialization of a JWT: three '.'-separated base64url parts whose first two parts decode to readable JSON. Replay reports for fixture ivschat-chat-token-and-messaging step task#2, operation CreateChatToken, expected_status 200, actual_status 200: `$.token: value_mismatch (expected '<shaped-not-asserted>', got 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOiIwQUhhamg3d1FLZnUiLCJqdGkiOiI4ZDIyMmM1...Iiwi<...>' )` — i.e. the actual value does not have the recorded value's shape. Decoded, the emulator's first part is the JOSE header {"alg":"HS256","typ":"JWT"} and the second is a claim set carrying `aud` (the room id), `jti` (the token's own hex identifier), `exp` (the token expiry as a NumericDate) and a `ses` claim holding the AES-GCM-sealed session; the third part is an HMAC-SHA256 signature. Only the `ses` claim is actually encrypted. This is deliberate in the code: services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/state/chat_tokens.rs documents the JWT rendering in its module doc and builds it in `seal_chat_token` (header from `chat_token_header`, claim set with aud/jti/exp/ses, then `{signing_input}.{base64url(hmac)}`), and create_chat_token.rs:252 hands that value straight to the response.

Why: a client relying on AWS's behavior gets two things wrong. (1) Opacity: AWS hands back an encrypted value that reveals nothing; the emulator hands back a value whose header and claim set any client can base64url-decode, exposing the room id, a token identifier and the expiry. Code or tests written against the emulator can come to read the token's claims (or tooling can log them) where against AWS there is nothing to read, and the emulator trains clients to treat IVS Chat tokens as inspectable JWTs — which they are not. (2) Syntax: the emulator's value contains '.' separators and has exactly three parts, so any client, proxy or test that validates, splits, or length-bounds the token — or that round-trips it through a layer sensitive to the character set — sees a structure AWS never produces. The value is carried verbatim as the chat endpoint's `token` query parameter, so its form is observable to every participant.

Fix: CreateChatToken's response-value minting, i.e. the token rendering in this service's state module (`state::chat_tokens::seal_chat_token` and the module's rendering decision) rather than the operation handler: render the sealed session as ONE opaque high-entropy run in the shape the recording carries, with no part separators and no plaintext-decodable header or claim set, keeping every claim (room, user, capabilities, attributes, token/session expiry) inside the sealed envelope and keeping the properties the recording does share — a long, per-call-unique, URL-safe value whose size follows its claims. `chat_token_claims` (the inverse used by the operations that accept a token) must be updated to read the new rendering so a token this service issues still resolves to its session.

Traces: ivschat-chat-token-and-messaging#task#2 (CreateChatToken, mismatch, 200 vs 200, $.token).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 57 steps total, 54 passed, 3 mismatched, score 94.7%, bootstrap_signal=false).

Divergence cluster (net-new; stub_path empty, owned_by empty):
  fixture_id: ivschat-chat-token-and-messaging
  step_key:   task#2
  service:    ivschat
  operation:  CreateChatToken
  verdict:    mismatch, expected_status 200, actual_status 200
  divergence_key: service=ivschat|CreateChatToken|status=200->200|keys=$.token
  affected (1): ivschat-chat-token-and-messaging#task#2
  detail: $.token: value_mismatch (expected '<shaped-not-asserted>', got 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJhdWQiOiIwQUhhamg3d1FLZnUiLCJqdGkiOiI4ZDIyMmM1ZWU1YjdmNjMxMTRjNzUwNzg3NDZkMjAxNmNkMmM0ZTNjNWJhZWM0OGQ0MzdmNWJkOTAwZTI2NTNmIiwiZXhwIjoxNzk2NDY3ODIxLCJzZXMiOiJRX2Y3d3J4VDl3THhPOGJtNHFQWUFhUWhJamtXWHh5ZTBQSTNXOGtCazU5...In0.dCB1NSG1oUP8-qo-LjjkT5Jioy_OLli7dz-CGqByx0Q')

The expectation is a SHAPE assertion, not a literal one: the per-run token value itself is not compared (the recorded value is reported as '<shaped-not-asserted>'), so what diverges is the value's form, not a per-run secret. Only $.token is flagged; the status, tokenExpirationTime and sessionExpirationTime all match.

Model backing the expectation (smithy_query on services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/smithy-model/com-amazonaws-ivschat-amazoninteractivevideoservicechat.json):
  CreateChatToken: POST /CreateChatToken, code 200 (codeDefaulted); output members token -> ChatToken (sensitive), tokenExpirationTime/sessionExpirationTime -> Time (date-time).
  ChatToken: {"type": "string", "sensitive": true} — no @length, no @pattern, i.e. the model pins no syntax; the operation doc is what states the value is "encrypted" with "Encryption keys ... owned by Amazon IVS Chat", and the member doc for `token` is "The issued client token, encrypted".

Emulator code producing the diverging form:
  services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/state/chat_tokens.rs — module doc chooses "the compact serialization of a JSON Web Token (RFC 7515 §3.1, RFC 7519 §3)" with CHAT_TOKEN_PARTS = 3 '.'-separated base64url parts; `seal_chat_token` builds header {"alg":"HS256","typ":"JWT"} + claim set {aud, jti, exp, ses} + HS256 signature and returns format!("{signing_input}.{sig}"). Only the `ses` claim is sealed; aud/jti/exp are client-readable.
  services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/ops/create_chat_token.rs:252-280 — handler mints via store.mint_chat_token(&session) and returns stored.token verbatim as the response `token`.

Not filed as separate findings: the recorded token's literal characters, the request id and the timestamps are per-run values and are not asserted.

Related open issues that do NOT cover this one: 20261204T175701Z-ivschat-input-constraint-validation-unenforced-and-miscounted-member.md (SendEvent attributes size limit and DeleteMessage reason length count — request validation, different operations, and it already owns the other two clusters in this replay), 20261118T013251Z-ivschat-the-native-chat-messaging-websocket-endpoint-is.md (the wss chat data plane is not served — that is the endpoint the token is carried TO, not the token's form), and 20261030T164443Z-ivschat-empty-bodied-204-tag-responses-omit-the.md (tag response framing).

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout (the replay harness does this automatically).
2. Call replay_wire_corpus() for trace set simparity-wire-aws-v1.
3. Replay fixture ivschat-chat-token-and-messaging, step task#2: POST /CreateChatToken with a roomIdentifier ARN for a room created earlier in the fixture and a userId, i.e. the body {"roomIdentifier": "<arn of the room created in the preceding step>", "userId": "<any 1..128 char id>"} (optionally capabilities and sessionDurationInMinutes).
4. Observe the 200 response's `token` member. AWS returns a single opaque encrypted run with no part separators and nothing that decodes to a readable document. The emulator returns a three-part, '.'-separated JWT: base64url-decoding part 1 yields {"alg":"HS256","typ":"JWT"} and part 2 yields a claim set with `aud` (the room id), `jti`, `exp` and the sealed `ses` claim. The replay marks the step a mismatch on $.token (value_mismatch against the recorded shape) while status, tokenExpirationTime and sessionExpirationTime pass.
5. To confirm a fix, re-replay ivschat-chat-token-and-messaging#task#2 and check that $.token no longer diverges.
