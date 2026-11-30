# External-schema projections

> **Status: normative and executable through M1.3 B9.** This document fixes the supported V1
> projection profiles between external schemas and Rastok
> [`DataType`](types.md). A Connector may implement a strict subset, but it may
> not reinterpret or weaken a refusal. Library iteration order and physical
> container layout never become type identity. The current plan package transports
> every resulting logical type and union discriminant, including the bound
> of `string(max)`, alongside instance ownership. B9
> implements the adapters in `rastok::schema_projection` and pins their reverse
> projections, physical union mappings and refusal corpus.

Schema projection is a boundary operation:

```text
external schema --parse/validate--> resolved DataType
resolved DataType --capability check--> canonical external schema
```

The no-std core sees only `DataType`. An adapter reports a path plus one of the
loss reasons below; it never falls back to `array<byte>` or `variant` when a schema
was supplied.

The core materialized carriers cover every logical family in this profile.
They normalize widths and representation parameters rather than copying the
schema into each value: narrower floats promote exactly to binary64, fixed
collections use their ordinary byte/array carrier, temporal counts normalize
to the canonical units in [`types.md`](types.md), and maps with non-string keys carry
canonical typed keys. `DataType::check_value_type` checks the omitted width, length,
unit, timezone and key constraints recursively. The B1 conformance matrix
exercises representative JSON, Avro and Arrow values; parsing and reverse
projection of the external schema documents themselves remain boundary work.

The external authorities for this profile are the
[JSON Schema 2020-12 Core](https://json-schema.org/draft/2020-12/json-schema-core)
and [Validation](https://json-schema.org/draft/2020-12/json-schema-validation)
vocabularies, the
[Apache Avro 1.12 specification](https://avro.apache.org/docs/1.12.0/specification/),
and the
[Apache Arrow columnar format](https://arrow.apache.org/docs/format/Columnar.html).
Rastok deliberately supports the strict subset below; a construct existing in
one of those authorities is not automatically admitted.

## 1. Shared rules

- External names are resolved before projection. Rastok aliases remain
  structural and disappear; a name survives only when it is a tagged-union
  discriminant.
- External field order is presentation. Struct fields, enum symbols and
  tagged cases enter their canonical name order.
- External nullability becomes `T?`. Missing/default behavior is an adapter or
  schema-evolution rule, not a second null value.
- Metadata, documentation, aliases, compression, offsets, dictionary indexes,
  dense/sparse layout and container block order do not enter `DataType`.
- Recursive, reference-cyclic and extension/custom schemas refuse in V1.
- A reverse projection succeeds only when it preserves every logical
  distinction. Otherwise it returns `UnsupportedTarget` or `LossyProjection`
  with the logical path.

The round-trip invariant is `project(reverse(type)) == type`. It does not
claim that `reverse(project(schema))` reproduces presentation or physical
choices that deliberately stay outside logical identity (for example Arrow
offset width or Avro decimal storage). A Connector retains its resolved
external schema and codec facts when those choices matter on the wire.

The stable loss vocabulary is:

| Reason | Meaning |
|---|---|
| `UnsupportedSource` | the external construct is outside the V1 profile |
| `UnsupportedTarget` | the target ecosystem has no admitted equivalent |
| `InvalidSchema` | the external schema violates its own profile |
| `RecursiveSchema` | a resolved reference reaches itself |
| `LossyProjection` | mapping would erase width, sign, parameter, field or discriminant |
| `AmbiguousUnion` | more than one structural branch can accept one value |
| `InvalidMapKey` | the key type is outside Rastok's canonical-key domain |
| `BudgetExceeded` | the resolved tree exceeds a core type budget |

## 2. JSON and JSON Schema

An untyped `json!` document produces `variant`; this section applies when a
JSON Connector or an explicit narrowing supplies a schema.

| JSON Schema form | Rastok projection |
|---|---|
| `null`, `boolean`, `string` | `null`, `bool`, `string` |
| `integer` without a range | `long`; values outside its range refuse at decoding |
| bounded integer whose inclusive bounds exactly equal one canonical signed/unsigned width | that exact fixed-width integer |
| `number` | `double`; a declared Rastok decimal instead reads the numeric token exactly |
| string `enum` with unique members | `enum`, symbols sorted canonically |
| homogeneous `array` | `array<T>`; exact `minItems == maxItems` becomes `array<T,N>` |
| object whose finite `properties` set is wholly `required`, with `additionalProperties: false` | closed `struct` |
| object with no named properties and one schema-valued `additionalProperties` | `map<string,V>` |
| type array containing `null` plus one type | optional union |
| `oneOf` / type array with several alternatives | structural union only when projected branches are provably pairwise disjoint |

Boolean schemas, `anyOf`, `allOf`, `not`, conditional schemas,
regex/pattern properties,
tuple-prefix arrays, mixed named-plus-additional object fields, optional
properties without an explicit boundary fill policy, required keys on a
homogeneous map, partial machine-width integer ranges, arbitrary
numeric/string constraints and `$dynamicRef` refuse in V1. A Connector may
validate such constraints before Rastok, but they do not masquerade as a
weaker type.

Narrowing a `variant` to a structural union tests all branches. Exactly one
must conform. Zero is a type mismatch; two or more is `AmbiguousUnion`. A
configured discriminator may instead target a tagged union; the discriminator
value is mapped to a declared case before its payload is checked.

Standard reverse JSON Schema projection succeeds only for distinctions the
2020-12 vocabularies can express exactly. Inclusive integer bounds preserve
fixed integer widths. `maxLength` preserves the bound on `string(max)`.
Avro and Arrow return `LossyProjection` at the bounded string's path,
including inside a record or collection. Decimal scale, temporal units/timezones, opaque bytes,
UUID semantics and tagged discriminants require a separately registered
target profile; no such extension vocabulary is part of V1. Without one the
adapter returns `UnsupportedTarget` rather than lying with plain `{"type":"number"}`,
`string` or an untagged `oneOf`.

## 3. Apache Avro

| Avro form | Rastok projection |
|---|---|
| `null`, `boolean` | same logical type |
| `int`, `long` | signed 32/64-bit integer |
| `float`, `double` | binary32/binary64 float |
| `bytes`, `string` | variable bytes/string |
| `fixed(size)` | `array<byte, size>` |
| record | closed struct; field defaults remain adapter data |
| array | variable array |
| map | `map<string,V>` (Avro keys are strings) |
| enum | Rastok enum; Avro symbol ordinal remains codec data |
| decimal logical type | decimal128 when `1..=38` precision and Avro's `0 <= scale <= precision` hold; `fixed` storage must also have enough signed bits for the declared precision |
| date/time/timestamp/local-timestamp logical types | matching date/time/timestamp/timestamp-ntz constructor |
| duration logical type | `interval(month_day_millis_unsigned)`; the three Avro `u32` components remain an exact type constraint and milliseconds normalize exactly to value nanoseconds |
| UUID logical type | `uuid` |
| union | structural when projected branches are pairwise disjoint; otherwise tagged |

An Avro union that needs tags derives stable case names from the fully
resolved Avro branch name; unnamed branches use their canonical schema name.
Names are unique after qualification. The Avro branch index maps explicitly
to that case and never enters Rastok identity. Two same-shape named records
therefore remain distinguishable without making ordinary record aliases
nominal.

Unknown logical types, recursive records, decimal256-sized precision and
unions that cannot obtain unique stable case names refuse. Avro's rule that
unnamed branches may not repeat the same underlying schema type is enforced
before projection; logical-type annotations do not make two `long` branches
distinct. Avro's container codec, sync markers and block order are
representation facts.

The Avro duration form is deliberately distinct from Arrow
`month_day_nano`: Avro uses unsigned 32-bit months/days/milliseconds, whereas
Arrow uses signed 32-bit months/days plus signed 64-bit nanoseconds. Treating
them as one interval type would widen both reverse projections and is
therefore forbidden.

## 4. Apache Arrow

| Arrow type | Rastok projection |
|---|---|
| null/bool | same logical type |
| signed/unsigned integer | same sign and bit width (8/16/32/64) |
| half/single/double float | binary16/32/64 float |
| decimal128 | exact precision and signed scale within Rastok's `decimal(p,s)` bounds |
| decimal32/64/256 | refused in V1; only decimal128 has a lossless reverse profile |
| binary/large-binary/view | variable bytes |
| UTF-8/large-UTF-8/view | string |
| fixed-size binary | fixed bytes |
| date/time/timestamp/duration/interval | exact unit and timezone parameters |
| struct | closed Rastok struct; Arrow field nullability becomes optional |
| list/large-list/list-view | variable array |
| fixed-size list | fixed array |
| map | Rastok map when its non-null projected key is in the canonical-key domain |
| dictionary | its decoded value type; Arrow schema metadata does not itself declare a closed symbol set |
| dense/sparse union | tagged union, using canonical child names as cases |

Arrow union type codes map explicitly to canonical case names. Dense versus
sparse layout and child buffer offsets do not enter the logical type. Duplicate
or empty child names, duplicate type codes, and children that cannot obtain a
stable case refuse. Reverse projection refuses a tagged union with more than
128 cases because one flat Arrow union cannot address another child with its
signed 8-bit type-code profile.

Run-end encoding projects to its decoded value type. Extension types,
tensors and schemas requiring recursive or custom interpretation refuse in
V1 unless a future registered projection owns an exact contract.

## 5. OpenAPI 3.0 and 3.1 project resolution

`rastok --resolve-open-api <project-dir>` is a compiler-tool boundary over the
same algebra, not a second schema language. It parses project `.rkg` sources,
discovers statically named `HttpClient` method/URL and `HttpServer` paths,
selects the unique OpenAPI 3.0/3.1 document describing each endpoint, and
writes `openapi.generated.rkg`. The generated file is deterministic ordinary
Rastok source; authored files are never rewritten. `--check` refuses a missing
or stale generated file, which lets a build or an LLM-driven edit loop verify
that checked-in types still describe the selected specifications.

The admitted schema subset is deliberately exact:

- local `#/components/schemas/...` references are expanded; recursive
  references refuse;
- `oneOf` becomes a structural union only when its projected branches are
  disjoint; a discriminator refuses until a lossless named mapping exists;
- OpenAPI 3.0 `nullable: true` and the OpenAPI 3.1 two-member
  `["null", T]` type form become `T?`;
- OpenAPI `integer` requires `format: "int32"` or `format: "int64"`; `type: "number"` is exact `decimal` unless
  `float` or `double` is explicit;
- strings project to `string`, `uuid`, `date`, `timestamp` or `array<byte>`;
  `maxLength` maps to `string(max)`, and the `media-type` format maps to `string`;
- an object is either a closed struct whose complete property set is required,
  or a pure `map<string,V>`. Optional-field absence, open structs, mixed named
  and additional fields, directional `readOnly`/`writeOnly` shapes, uncarried
  constraints, recursion and unknown formats refuse rather than weaken to
  `variant`.

Endpoint discovery itself is strict: a dynamic URL/path cannot be guessed,
zero matching specifications is missing, and two matches are ambiguous. The
resolver generates all components from every selected document and rejects a
same-named component with different structure. A component that collides with
an authored type also refuses: the generated file never shadows, edits or
silently adopts user-owned source. Generated type aliases are structural; a
graph still chooses where to pin or narrow its Connector ports.

## 6. Conformance evidence

Each projection implementation must ship table-driven fixtures that prove:

1. every supported row maps to the exact canonical `DataType`;
2. declaration order, map iteration order and physical union layout do not
   change canonical bytes;
3. reverse projection either round-trips or reports a path-specific loss;
4. every unsupported row refuses with one reason from §1;
5. Avro branch indexes and Arrow type codes preserve the selected Rastok
   union case without becoming logical identity;
6. JSON structural-union narrowing distinguishes zero, one and multiple
   matching branches.

The executable corpus is `crates/rastok/tests/schema_projections.rs` plus the
OpenAPI projection/resolver tests in `rastok::schema_projection::openapi` and
`rastok::openapi`. It tests
the public projection boundary, not private parser choreography; package/type
round trips and runtime conformance remain independently pinned by the type and
multiport suites.
