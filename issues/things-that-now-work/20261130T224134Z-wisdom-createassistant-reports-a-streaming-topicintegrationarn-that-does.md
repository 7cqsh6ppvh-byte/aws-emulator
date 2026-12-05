Issue-Source: trace-sweep-divergence
Issue-Trace: wisdom-assistant-association-error-paths
Issue-Step: setup#1
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wisdom-assistant-association-error-paths
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom|CreateAssistant|2xx->2xx|$.assistant.integrationConfiguration.topicIntegrationArn
Issue-Commit: 6dc3c1b92299ac9e3e12b7de93901c7335a139a7

# wisdom CreateAssistant reports a streaming topicIntegrationArn that does not match the assistant's integration topic

> _Note: this issue was identified against the code base at commit `6dc3c1b92299ac9e3e12b7de93901c7335a139a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAssistant

## Description
ONE root cause, found by replaying the wire corpus (trace set simparity-wire-aws-v1) against the `wisdom` service. The other seven wisdom divergence clusters in this replay are reported as owned by the open issue 20261127T234914Z-wisdom-seven-wire-divergences-in-the-knowledge-base.md and are NOT restated here; the open issues 20261127T201644Z-wisdom-eight-divergences-in-the-content-upload-plane.md, 20261128T130600Z-wisdom-content-apis-skip-the-quick-responses-knowledge.md, 20261129T064201Z-wisdom-searchcontent-refuses-an-out-of-set-searchexpression.md, 20261129T104651Z-wisdom-createassistant-refuses-an-over-length-name-with.md, 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md and 20261129T193503Z-wisdom-retrieve-skips-retrievalconfiguration-input-validation-and-uses.md cover other wisdom behavior (content upload lifecycle, type gating on GetContentSummary/ListContents, search-filter and name-constraint refusal wording, Retrieve validation) and none of them covers the assistant's integration topic.

=== Cause 1 of 1: the assistant's reported integration topic is an ARN the service composes for itself rather than the assistant's integration topic the recording establishes ===
AWS: Smithy - `CreateAssistant` (POST /assistants, 200) returns `assistant` -> `AssistantData`, whose optional `integrationConfiguration` targets `AssistantIntegrationConfiguration`; its single member `topicIntegrationArn` targets `GenericArn` (@length 1..2048, @pattern `^arn:[a-z-]+?:[a-z-]+?:[a-z0-9-]*?:([0-9]{12})?:[a-zA-Z0-9-:/]+$`) and is documented as "The Amazon Resource Name (ARN) of the integrated Amazon SNS topic used for streaming chat messages." `CreateAssistantRequest` models NO member for it (input is clientToken/name/type/description/tags/serverSideEncryptionConfiguration), so the value is entirely service-chosen and the response is the only place a client learns it. Beyond that the model says nothing about how the ARN is formed: recorded behavior only. In the recording, the 200 body's `$.assistant.integrationConfiguration.topicIntegrationArn` is the assistant's integration topic as the corpus holds it - the fixture asserts that member against the corpus binding `{{topic_arn}}` for this trace set, i.e. the integration topic that is established for the assistant rather than a value each responder invents.
Emulator: answers 200 but reports an ARN of its OWN composition that does not satisfy that assertion - replay records `$.assistant.integrationConfiguration.topicIntegrationArn: value_mismatch (expected '{{topic_arn}}', got 'arn:aws:sns:<region>:<account>:wisdom-assistant-<assistantId>')`. The reported name is built by the shared helper's `topic_name(service_name, assistant_id)` = `format!("{service_name}-assistant-{assistant_id}")`, which CreateAssistant provisions in Amazon SNS over the in-process callback and then stores on the assistant record; the recorded run's concrete region, account and uuid are per-run values and are NOT the requirement - the requirement is that the member report the assistant's integration topic the corpus binds, not a locally minted name.
Why: `topicIntegrationArn` is the ONLY way a client learns which Amazon SNS topic carries an assistant's chat-message stream, and the client cannot supply or guess it. A caller that reads the member and then subscribes, grants publish permission, or cross-checks the topic against the integration it already has, resolves a topic that is not the one the assistant is integrated with - so chat-message streaming silently delivers nothing, while on the emulator the same code looks correct because the emulator both mints and serves the mismatching ARN consistently. Note the status, the envelope and every other member of this 200 body match; this is a value defect in one member, which is why it is filed LOW.
Fix: the integration-topic provisioning the CreateAssistant handler drives, and the assistant record's `topic_integration_arn` it stores - i.e. the shared streaming-topic helper that names the topic and the handler's second critical section that writes the ARN onto the record and projects it into `AssistantData.integrationConfiguration`. The reported ARN must be the assistant's integration topic the corpus binds, and (because DeleteAssistant releases and GetAssistant/ListAssistants re-report it) the same value must be the one every later read of the assistant answers.
Traces: wisdom-assistant-association-error-paths#setup#1 (cluster `service=wisdom|CreateAssistant|status=200->200|keys=$.assistant.integrationConfiguration.topicIntegrationArn`, affected_count 1).

## Evidence
Replay of trace set simparity-wire-aws-v1 against this checkout: emulator_up=true ("/__admin/health answered 200 and the :34095 data listener accepts"), bootstrap_signal=false, 18 fixtures replayed, 128 steps - 110 passed, 18 mismatched, 0 errored, 0 blocked, score 85.9%, 8 divergence clusters. Seven of the eight clusters carry owned_by 20261127T234914Z-wisdom-seven-wire-divergences-in-the-knowledge-base.md and are skipped. The one net-new cluster (stub_path empty, owned_by empty):

  fixture_id: wisdom-assistant-association-error-paths
  step_key:   setup#1
  service:    wisdom
  operation:  CreateAssistant
  verdict:    mismatch
  expected_status: 200, actual_status: 200
  divergence_key: service=wisdom|CreateAssistant|status=200->200|keys=$.assistant.integrationConfiguration.topicIntegrationArn
  detail: $.assistant.integrationConfiguration.topicIntegrationArn: value_mismatch (expected '{{topic_arn}}', got 'arn:aws:sns:us-west-2:000000000000:wisdom-assistant-2173f45d-708f-ae20-7200-33a372bcc169')
  affected (1): wisdom-assistant-association-error-paths#setup#1

The actual value quoted above is that run's output: `us-west-2` is the request region, `000000000000` the emulator's account and `2173f45d-708f-ae20-7200-33a372bcc169` the assistant id minted by that run - none of the three is a requirement. What diverges is that the member does not carry the assistant's integration topic the fixture binds (`{{topic_arn}}`) but an ARN the service composed from its own topic-naming rule.

Code grounding:
- services/service-com-amazonaws-wisdom-wisdomservice/src/ops/create_assistant.rs: after the first critical section the handler calls `service_common::assistant_streaming_topic::provision(ctx.callback(), &region, crate::state::ARN_NAMESPACE, &assistant_id)`, then writes the answer onto `assistant.topic_integration_arn` and answers from `assistant.to_data()`.
- services/common/src/assistant_streaming_topic.rs: `fn topic_name(service_name, assistant_id) -> format!("{service_name}-assistant-{assistant_id}")`, used by `provision` as the Amazon SNS `CreateTopic` name; the ARN that service answers is what the assistant reports (`release` deletes it on DeleteAssistant).

Model grounding (services/service-com-amazonaws-wisdom-wisdomservice/smithy-model/com-amazonaws-wisdom-wisdomservice.json): CreateAssistant input has no topic member; AssistantData.integrationConfiguration -> AssistantIntegrationConfiguration.topicIntegrationArn -> GenericArn, @length 1..2048, @pattern ^arn:[a-z-]+?:[a-z-]+?:[a-z0-9-]*?:([0-9]{12})?:[a-zA-Z0-9-:/]+$, doc "The Amazon Resource Name (ARN) of the integrated Amazon SNS topic used for streaming chat messages."

## Steps to Reproduce
1) Boot the emulator from this checkout and replay the wisdom fixture `wisdom-assistant-association-error-paths` of trace set simparity-wire-aws-v1; the first setup step (setup#1) diverges.
2) Equivalently by hand: POST /assistants with a body such as {"name":"<any name matching ^[a-zA-Z0-9\\s_.,-]+>","type":"AGENT"}.
3) Read `$.assistant.integrationConfiguration.topicIntegrationArn` from the 200 body: the emulator answers an ARN of the form arn:aws:sns:<request region>:<emulator account>:wisdom-assistant-<the assistantId it just minted>, composed by services/common/src/assistant_streaming_topic.rs::topic_name.
4) Compare it against the integration topic the fixture binds for that assistant (`{{topic_arn}}`): the values differ, so the step is reported as a value_mismatch on that member while status, envelope and every other AssistantData member match.
5) GET /assistants/<assistantId> and confirm the same locally minted ARN is re-reported, so the mismatching value is what every later read of the assistant also serves.
