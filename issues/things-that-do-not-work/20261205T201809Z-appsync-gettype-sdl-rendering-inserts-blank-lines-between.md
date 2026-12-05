Issue-Source: trace-sweep-divergence
Issue-Trace: appsync-type-sdl-json-format-fidelity
Issue-Step: task#14
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: appsync-type-sdl-json-format-fidelity
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync|GetType|2xx->2xx|$.type.definition
Issue-Commit: 6e36dc1ea92ddaa53370c229f72a1876648fd943

# AppSync GetType SDL rendering inserts blank lines between field definitions and before the closing brace

> _Note: this issue was identified against the code base at commit `6e36dc1ea92ddaa53370c229f72a1876648fd943`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetType

## Description
One cause.

Cause 1 of 1: GetType with format=SDL re-renders the stored type definition with extra newlines, so the returned `type.definition` string is not the layout AWS emits (fixture appsync-type-sdl-json-format-fidelity, step task#14).

AWS: Smithy: GetType (GET /v1/apis/{apiId}/types/{typeName}, format @required, TypeDefinitionFormat = SDL|JSON) returns shape `Type` whose member `definition` is documented only as "The type definition." The model does not specify the whitespace layout, so this is recorded behavior only: the recording shows AppSync rendering the SDL block with the type/keyword header, the opening brace on its own line, exactly ONE newline separating consecutive field definitions, and the closing brace placed immediately after the last field's text with no intervening blank line (the whole string ending in a single trailing newline). In the recorded step a type whose fields are `color`, `meta` and `createdAt` comes back as `input <TypeName>\n\n{\n<field1>\n<field2>\n<field3>}\n` — the type name, the field names and their types are values taken from the CreateType/UpdateType request, while the newline placement (one separator per field, brace closing on the last field's line, one trailing newline) is the fixed part of the layout.

Emulator: the same GetType call returns 200 with the fields present but with THREE newlines between consecutive field definitions and a blank line before the closing brace: `input <TypeName>\n\n{\n<field1>\n\n\n<field2>\n\n\n<field3>\n\n}\n`. Replay reports `$.type.definition: value_mismatch (expected 'input WidgetInput\n\n{\ncolor: Color\nmeta: AWSJSON\ncreatedAt: AWSDateTime}\n', got 'input WidgetInput\n\n{\ncolor: Color\n\n\nmeta: AWSJSON\n\n\ncreatedAt: AWSDateTime\n\n}\n')`. Status (200) and every other member of `Type` match; only the definition text's whitespace diverges, and the defect is per-field, so it grows with the number of fields in the type.

Why: a client that stores the SDL AppSync hands back and diffs it against the SDL it submitted (schema drift detection, CloudFormation/CDK-style change detection, `git diff` of exported schema files, golden-file tests over GetType output) sees a spurious change on every field of every type, even when nothing was modified. Byte-for-byte round-tripping of a type definition through CreateType/UpdateType then GetType does not hold on the emulator, and SDL re-assembled from per-type definitions grows two blank lines per field each time it is round-tripped.

Fix: the SDL rendering path behind GetType — the serializer that reconstructs a type's `definition` string from the stored type/field model in the appsync type store (the same renderer GetType's format=SDL branch uses). It must join field definitions with a single newline and emit the closing brace directly after the last field rather than appending a newline per field and a blank line before the brace. The JSON format branch of the same operation matched in this fixture, so the stored model is intact and only the SDL emitter's line joining is wrong.

Traces: appsync-type-sdl-json-format-fidelity#task#14 (GetType, format=SDL). Not covered by any open issue: the appsync response-document fidelity issue 20261122T111346Z-appsync-response-document-fidelity-getintrospectionschema-omits-schema-directives.md covers GetIntrospectionSchema's missing __schema.directives and EvaluateCode diagnostics, and 20261108T213015Z-appsync-2-net-new-causes-updatetype-is-an.md covers UpdateType being a 501 stub; neither carries this fixture/step or the SDL whitespace layout.

## Evidence
Fixture appsync-type-sdl-json-format-fidelity, step task#14, operation GetType (format=SDL). Expected status 200, actual status 200.

Divergence detail as reported by replay:
  $.type.definition: value_mismatch
    expected: 'input WidgetInput\n\n{\ncolor: Color\nmeta: AWSJSON\ncreatedAt: AWSDateTime}\n'
    actual:   'input WidgetInput\n\n{\ncolor: Color\n\n\nmeta: AWSJSON\n\n\ncreatedAt: AWSDateTime\n\n}\n'

Fixed part of AWS's layout (the requirement): one '\n' between consecutive field definitions; closing '}' immediately after the last field's text; single trailing '\n'.
Variable part (from the request, not a requirement): the type keyword/name (`input WidgetInput`) and the field names and types (`color: Color`, `meta: AWSJSON`, `createdAt: AWSDateTime`).

Emulator delta: two extra '\n' per field separator and one extra '\n' before '}'.

Smithy citations: GetType -> output shape Type; Type$definition : String ("The type definition."); GetType$format : TypeDefinitionFormat @required with values [SDL, JSON]; http GET /v1/apis/{apiId}/types/{typeName}, success code 200. The model does not constrain whitespace, so the layout requirement is taken from the recorded AWS response.

## Steps to Reproduce
1. Boot the emulator and replay fixture appsync-type-sdl-json-format-fidelity.
2. CreateGraphqlApi, then CreateType with format=SDL for a type with three or more fields (e.g. an `input` type with fields color/meta/createdAt).
3. Call GetType with that apiId/typeName and format=SDL (GET /v1/apis/{apiId}/types/{typeName}?format=SDL) — this is step task#14 of the fixture.
4. Compare the returned $.type.definition byte-for-byte with the SDL that was submitted: the emulator's response separates each field with three newlines and puts a blank line before the closing brace, where AWS uses one newline per field and closes the brace on the last field's line.
