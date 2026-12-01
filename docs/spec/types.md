# Rastok logical data types

> **Status: normative and executable through M1.6 H4.1.** A construct outside
> the admitted profiles continues to refuse by name and path; it never falls
> back to a weaker payload type.
>
> **Implementation checkpoint (B9, 2026-08-15).** The no_std
> core owns the complete `DataType` and materialized `Value` algebras for the
> strict JSON Schema, Avro and Arrow profiles; the `expr` engine consumes those
> authorities. Deterministic `is`/`as` narrowing for precise,
> structural-union and tagged-union targets is executable in memory. Tagged
> constructors and contextual structural-union wrapping are checked,
> executable and transported; `err` uses the same emission path as any port.
> The current plan package transports the parent-linked lexical owner tree,
> instance-key/lifetime descriptors, type/value/expression registry, total
> effective port table and annotation side-tables. Standard-layer projection adapters implement the
> exact external profiles, including physical union-selector mappings and
> path-specific loss refusals. Unchecked structural access through `variant`
> is closed. Unsupported package versions are refused, not migrated.

Rastok owns the logical type system of envelope payloads. The expression
language, Connectors, codecs, guest frontends, state and metadata consume
that system; none of them defines a competing one.

## 1. Four planes, one vocabulary

These planes are orthogonal:

| Plane | Question | Authority |
|---|---|---|
| Logical type | What value does the graph manipulate? | `DataType`, resolved in the graph schema |
| Internal representation | How is that value held now? | `Materialized(Value)` or `Encoded { encoding, bytes }` |
| Connector codec | How does an external boundary turn bytes into a value, or a value into bytes? | the instantiated Connector contract |
| External content type | What does the outside protocol call those bytes? | `meta.ext.content_type` |

The persisted and transported representation of `data` is bytes. That
does **not** make every logical payload `array<byte>`: `array<byte>` is the logical
type of opaque binary content. An Avro document can be a logical
`struct` represented as Avro; an Arrow IPC buffer can be a logical
`array<struct>`; a PDF whose structure Rastok does not interpret is
logical `array<byte>` represented as raw bytes.

The full logical type is resolved through the emitting graph's schema
and `graph_version`; it is not repeated as a complete tree in every
envelope. A union value still carries the discriminant needed to recover
its selected case.

## 2. The logical type tree

The type family is:

```text
DataType = scalar
         | struct
         | map
         | array
         | enum
         | union
         | variant
```

Scalars include `null`, `bool`, signed and unsigned integers with an
explicit width, floating-point values with an explicit width, exact
`decimal(p,s)`, exact `decimal`, `string`, bounded `string(max)`, `array<byte>`
and the logical families anchored on
Arrow semantics (`date`, `time`, `timestamp`, `timestamp_ntz`,
`duration`, `interval`, `uuid`). Fixed-size binary and fixed-size lists
carry their size as a type parameter. Integer and floating widths,
temporal units, timezone semantics and decimal bounds are part of the
canonical type, never host-dependent defaults. Friendly source aliases
such as `int`, `long`, `float` and `double` resolve to those explicit
canonical parameters.

The canonical scalar constructors and source aliases are exact:

| Canonical constructor | Admitted parameters | Source spellings |
|---|---|---|
| `signed(bits)` | 8, 16, 32 or 64 bits | `sbyte`, `short`, `int`, `long` |
| `unsigned(bits)` | 8, 16, 32 or 64 bits | `byte`, `ushort`, `uint`, `ulong` |
| `float(bits)` | IEEE binary16, binary32 or binary64 | `half`, `float`, `double` |
| `decimal(precision, scale)` | decimal128 only: `1 ≤ precision ≤ 38`, `-38 ≤ scale ≤ 38` | `decimal(p,s)` |
| Free-scale decimal | 38 significant digits, scale from -6143 to 6144, never binary floating point | `decimal` |
| Compact byte array | variable, or fixed `1 ≤ length ≤ 2³¹-1` | `array<byte>`, `array<byte,N>` |
| `string`, `bool`, `null`, `uuid` | no parameter | same word |
| `string(max)` | At most `max` Unicode scalar values; zero admits the empty string | `string(255)` |
| `date(unit)` | `day | millisecond`; `date` defaults to `day` | `date`, `date(unit)` |
| `time(unit)` | `second | millisecond | microsecond | nanosecond`; `time` defaults to `nanosecond` | `time`, `time(unit)` |
| `timestamp(unit, zone)` | the four time units; `zone = utc | named(string)` | `timestamp`, `timestamp(unit, "zone")` |
| `timestamp_ntz(unit)` | the four time units; deliberately no zone | `timestamp_ntz`, `timestamp_ntz(unit)` |
| `duration(unit)` | the four time units; default nanosecond | `duration`, `duration(unit)` |
| `interval(unit)` | Arrow: `year_month | day_time | month_day_nano`; Avro: `month_day_millis_unsigned` | `interval(unit)` |

Write `int`, not `int32`; `ulong`, not `uint64`; and `half`, not `float16`. An unsigned literal takes the first of `uint` and
`ulong` that holds it: `7u` is `uint`, `4294967296u` is `ulong`. A declared
`uint` cannot hold that larger literal.

Current source subset: temporal declarations accept the bare `date`,
`time`, `timestamp`, `timestamp_ntz` and `duration` names with the defaults
listed above. Parameterized temporal types, `interval(unit)`, and fixed
arrays with an element other than `byte` belong to the logical model, but
their source declarations are deferred explicitly with `E-PARSE-DEFERRED`.
There is no built-in bare `interval` type in this subset. This restriction
does not apply to value constructors such as `duration("2s")`.
Source map literals have string keys only. For `map<string(n), V>`, each
decoded key must fit the bound, even if its value is computed at runtime.
A non-string key type admits the empty literal `{:}`, but no nonempty
literal spelling yet.

`timestamp` with no arguments is `timestamp(nanosecond, utc)`. A named
timezone is identity material; the spellings `UTC`, `Etc/UTC` and
`+00:00` normalize to the canonical `utc` case. A timezone-naive value is
not UTC by omission: it is `timestamp_ntz`. Offset widths for variable
text/binary and Arrow dense/sparse, dictionary or run-end layouts are
representation facts and do not create logical types.

`Value` carries the canonical data, not a second copy of its surrounding
`DataType`. The resolved port/state/schema selected through `graph_version`
owns constraints such as integer and float width, fixed collection length,
decimal precision, temporal unit and timestamp timezone. An envelope does not
repeat that tree merely because its payload is materialized.

Where a declaration, field, collection element, port, Lab step or Connector
setting expects an integer, an integer literal takes that type if its signed
value fits. The `u` suffix does not override this context: `7u` in an
`int` position is the signed value 7. Otherwise `E-PORT-TYPE` gives the
literal and both bounds. The expected type reaches both arms of a
conditional: `c ? 1 : 2` in a `uint` position yields a `uint`.

A numeric literal at a typed position, or opposite a numeric operand,
takes the type it meets if its value fits. An integral fraction such as
`7.0` fits an integer. A floating destination accepts either an exactly
representable value or one whose shortest rendering denotes the written
number: `4.099999904632568359375` and `0.1` both fit `float`.
`0.123456789` and `16777217` do not: they would become `0.12345679`
and `16777216`. Without a destination, `7` is an `int` and `1.5` a
`double`.

An optional default and the opposite operand of an integer comparison or
arm of a conditional also supply an expected integer type. Equality uses
the present type of an optional integer: if `u: uint?` holds seven,
`u == 7` is true; if it is null, the comparison is false. `!=` is the
complement in both cases. A computed integer uses its common type with the
other operand. `int` and `uint` meet at `long`; `long` and `ulong` do not meet.

### Numeric widening and the common type

A computed integer fits a binary float if its entire range fits the
significand: binary16 holds 8-bit integers, binary32 holds 16-bit
integers, and binary64 holds 32-bit integers, signed or unsigned.
For `decimal(p,s)`, an integer requires nonnegative scale and enough
whole places (`p - s`): 3, 5 and 10 for 8-, 16- and 32-bit integers,
respectively; 19 for a signed 64-bit integer and 20 for an unsigned one.
A decimal fits another if both its scale and its whole places
fit. Arrays, map values and struct fields apply the same rule to their
contents. A float widened to double or erased into variant keeps what it
displays at its source width. Across a wire the receiving port reads this
value without changing the envelope or its identity. A literal also fits
a narrower float if it first fits binary64 exactly or by its shortest
rendering and that binary64 value is exact at the narrower width.

| With | int | long | uint | float | double | decimal |
|---|---|---|---|---|---|---|
| int | int | long | long | none | double | decimal |
| long | long | long | long | none | none | decimal |
| uint | long | long | uint | none | double | decimal |
| float | none | none | none | float | double | none |
| double | double | none | double | double | double | none |
| decimal | decimal | decimal | decimal | none | none | decimal |

An integer and a fixed decimal, or two fixed decimals, meet at the
smallest fixed decimal that holds both. If that would require more
than 38 digits, their common type is the free-scale `decimal`.
Arithmetic and comparison operands
use their common type. A conditional, a collection literal or an optional
default uses peer types when its result is inferred. At a declared numeric
destination, each conditional arm, list element, map value or possible
result of `.orValue()` must fit that destination directly. These values
need not share another fixed type.
For example, `decimal(38,0)` and `decimal(30,10)` both fit a declared
`decimal`; neither is rescaled to the other's scale. A common type does not
add arithmetic or ordering on fixed or free-scale decimals. Decimals compare by value:
`19.90` at scale two equals `19.900` at scale three. Comparison changes
neither stored scale. Equality with null is unchanged.

The materialized carriers are consequently smaller than the type algebra:

- signed integers use one `i64` carrier and unsigned integers one `u64`
  carrier; the declared width is checked by `DataType`;
- binary16 and binary32 values are promoted exactly into the binary64
  carrier. Conformance to a narrower float requires an exact round trip;
  canonical NaN and signed zero remain value distinctions;
- variable/fixed bytes share one byte sequence, and variable/fixed arrays
  share one sequence. The declared length and element homogeneity remain in
  the type; a `variant` array may remain dynamically heterogeneous;
- a date is canonical whole days; time and duration use signed i64
  nanoseconds. A `timestamp` or `timestamp_ntz` carries signed i64 seconds
  and a nonnegative nanosecond fraction smaller than one billion. Negative
  instants use floor seconds. The declared unit constrains precision, not
  the seconds range; year 0001, pre-1678 dates and year 9999 are representable.
  An external value outside this carrier refuses instead of overflowing.
  An interval keeps its month/day/nanosecond components. Unit, timezone and
  external physical width remain type parameters (D-2026-10-23-2);
- UUID carries exactly 16 network-order bytes;
- maps with `string` or `string(n)` keys use the same string-keyed form;
  other admitted key types use canonical tagged key values. Two canonically
  equal keys refuse;
- enum symbols and both union discriminants remain in the value because they
  select semantic data, not merely a schema constraint.

Canonical map keys and Node-instance keys deliberately share one scalar/enum
leaf domain, but they are not the same shape domain. A map key is one admitted
leaf. An instance key may additionally be a closed, recursively nested
`struct` whose every leaf is admitted. Optional fields (structural unions with
`null`), floats, dynamic values and collections refuse at any depth. Both use
the same canonical tagged value bytes, so extending instance addressing does
not widen map-key semantics or create a second encoding authority.

A decimal value carries scale because scale is part of its exact canonical
value, but does not repeat precision; conformance checks its coefficient
against the declared precision and requires its carried scale to equal the
declared scale. A schema-less exact-number value may use the wider decimal128
exponent domain (`-6143..=6144`) already fixed by the value registry;
narrowing it to `decimal(p,s)` rescales it **exactly** to the declared `s` in
`-38..=38`. Integers enter with scale zero. Increasing the scale pads the
coefficient with zeros; decreasing it is legal only when every removed digit
is zero. Coefficient overflow, an inexact scale reduction, or excess declared
precision is `NoMatch`, never rounding. The narrowed value then carries the
declared scale, irrespective of whether it came from a minimal-scale JSON
number, `decimal("...")`, or an already typed decimal. `decimal` and `variant`
are types, not wrapper values: their values retain the concrete canonical
scalar or tree cases they contain, but do not remember constraints discarded
by an explicit conversion to `variant`.

`decimal` is a closed exact-numeric scalar, not a floating-point escape
hatch: it preserves whether its value is an integer or a bounded exact
decimal until an explicit narrowing chooses a fixed integer, decimal or
floating representation. A declared JSON decimal is read exactly;
it does not make unrelated fields dynamically typed. Equality of two
`decimal` values uses their mathematical value, including inside a
collection, a record or a Lab expectation. For example, seven and the
exact decimals `7.0` and `7.00` are equal. Comparison does not change
their canonical bytes or rendering; a declared `decimal(p,s)` keeps its scale.
`decimal` is not a map or instance key type.

At a declared `decimal`, `decimal(p,s)`, `long` or `ulong` position, a JSON
string may spell a number. The complete string must follow the JSON number
grammar and fit exactly. For example, `"9007199254740993"` enters `long`
without a floating-point conversion. Writing the value emits a number, not
a quoted string. An untyped string stays a string until explicitly converted.

- `struct` is a record with named fields. Field order is presentation;
  field names and resolved types are semantics.
- `map<K,V>` is a homogeneous keyed collection. Its admitted key domain
  must have a total canonical representation.
- `array<T>` is an ordered homogeneous sequence.
- `enum` is a closed set of named unit cases.
  An enum value is written as its bare symbol, in a position whose expected
  type is that enum: a struct field, a port, a state cell, a typed list
  element (including nested lists), or the other
  operand of `==` / `!=` against an enum value. Lab injections,
  expectation values and mock outputs follow the same rule. An expected
  `E?` resolves bare symbols exactly as enum `E` does; a union with several
  non-null branches supplies no enum-symbol context. A literal written to
  `array<E>?` or `map<string,E>?` retains the element or value context `E`,
  including nested collections and optional elements. The symbol
  introduces no binding and is not an expression name elsewhere. If a
  visible binding has the same spelling as a symbol of the expected enum,
  the program refuses at check; it never chooses silently.
- A **structural union** (`A | B`) selects one pairwise-disjoint logical
  branch from the value's type. `T?` is the optional spelling built from
  `T` and `null`.
  A map literal written to `map<K,V>?` checks its entries against `V`
  before constructing the optional map, including when `V` is optional.
- A **tagged union** has named cases with optional payloads. The case name
  is semantic data and remains visible at runtime; it is the form used
  for protocol and lifecycle outcomes such as `ProcessExit`.
- `variant` is the sole explicitly dynamic type: a self-describing tree,
  notably produced by JSON and jq. It must be narrowed before typed
  structural use.

`table` is not a type. It is the relational view of
`array<struct<...>>`; Arrow/Polars/SQL representations do not add a
second logical family.

A `string(max)` keeps ordinary string data and at most `max` Unicode scalar
values. It enters an unbounded `string` or a string with a larger bound.
A string literal that fits may also supply a bounded union branch or
collection member. The same check applies in Lab injections and expectations.
If a dynamic string does not prove the bound, use `as? string(max)` and
handle null. JSON Schema carries `maxLength`. Avro and Arrow cannot preserve
the bound: exact projection returns `LossyProjection` at the path of the
bounded string.
MIME is not a value type. The reserved external content-type field also
requires one concrete media type, including its parameters
([envelope §5.2](envelope.md#52-metaextcontent_type--the-payload-coupling-invariant)).

Named type declarations are structural aliases. Their fully resolved
expansion is the type identity, so renaming an alias does not change a
plan. Tagged-union case names are not aliases and do affect identity.
Recursive aliases remain illegal in v1.

The standard library makes `FileExit`, `ProcessExit`, `HttpClientExit`,
`HttpServerExit` and `WebSocketExit` available in every compilation unit,
without an import or a local declaration. They resolve to the same logical
types as the corresponding Connector ports, including in aliases, nested
types and `is`/`as`. Their names cannot be redeclared (`E-NAME-RESERVED`).
Only their resolved structures enter a plan, not this implicit type scope.
See [stdlib.md §1.2](stdlib.md#12-standard-types-in-source).

**Flat data declarations implemented; annotation binding still staged:** [D-2026-09-15-5](decisions.md#d-2026-09-15-5--define-flat-annotation-capable-structs-with-one-type-system)
adds the flat annotation-capable declaration `type Name = @struct { ... }`.
Its data values reuse ordinary struct/scalar types; its annotation definition
and interpretation authority are separate from structural value equality.
[annotations.md](annotations.md) owns that target and its alias/flatness rules.
No general struct-field omission, inheritance or new Value family is admitted
by this source slice. New annotation applications remain fail-closed until
their definitions and bindings are transportable.

### 2.1 Canonical composite invariants

The resolved tree admits no source-order aliases:

- struct fields are closed, unique and sorted by field-name UTF-8 bytes;
  an open `struct { .. }` exists only as a compiler constraint and must be
  closed before a validated plan is built;
- enum symbols and tagged-union cases are unique and sorted by their UTF-8
  bytes; enum declaration order and an external ordinal stay adapter facts;
- an array carries an element type and optional fixed length; `array<T>` is
  variable and `array<T,N>` is fixed (including `N = 0`);
- a map carries both key and value types. V1 map keys are closed scalar or
  enum types with a total canonical value encoding: bool, fixed-width
  integer, string, bytes/fixed bytes, `decimal(p,s)`, date/time/timestamp/duration,
  uuid or enum. Float, free-scale `decimal`, null, interval, variant and every composite
  key refuse by path;
- nonempty string-keyed maps and non-string-keyed maps have one materialized
  spelling each; the latter are order-insensitive and sort by canonical
  tagged key bytes. The empty map has no key witness and inhabits every map
  type. It keeps the existing canonical form `[16, []]`; its key and value
  types belong to its declared destination, not to the empty value;
- structural-union branches are flattened, unique, pairwise disjoint and
  sorted by their canonical type bytes. Optional `T?` resolves to that same
  union with `null`; source branch order is not identity;
- tagged-union cases are named semantic discriminants. Each case carries a
  closed struct payload (the empty struct is the unit case). A tagged value
  stores the case name plus that payload; case order is not identity.

A structural-union value stores the selected canonical branch index as well
as its value. Although disjointness lets Rastok verify the selection, keeping
the discriminant preserves an Avro/Arrow choice at opaque and replay
boundaries. A mismatching discriminant is malformed data, never recomputed
as first-match-wins. The index is relative to that **exact resolved union**.
A union widens to another if every source branch has a unique destination.
For each branch, first prefer the identical type, then an existing
representation-compatible assignment, then a unique new widening. An
ambiguous widening is refused. The selected index is relative to the
destination union; copying an index between different unions would not
preserve its meaning. This is a typed conversion, not a repair of malformed
data at a boundary.

Every type is checked against its budgets before admission into a resolved
or validated form: nesting ≤ 128, expanded nodes ≤ 4096,
fields/symbols/cases ≤ 256 per composite, and fixed sizes fit the declared
31-bit bound. These are validity rules of `DataType`, not parser
implementation limits or promises about allocator capacity.

### 2.2 JSON, Avro and Arrow are projections, not rival type systems

`DataType` is deliberately expressive enough to project the supported
JSON Schema, Avro and Arrow schema profiles without losing a logical
distinction. Those ecosystems do not become three alternative type
authorities:

| External schema | Required logical projection |
|---|---|
| JSON / JSON Schema | null, booleans, exact numbers, text, arrays, objects/maps, enums and exclusive unions (`oneOf` or an unambiguous type array) |
| Avro | primitives and logical types, records, arrays, maps, enums, fixed binary, nullability and unions |
| Arrow | signedness and widths, text/binary/fixed binary, decimal and temporal parameters, struct, list/fixed-size list, map and unions |

The exact supported profiles and every named refusal are fixed by
[`schema-projections.md`](schema-projections.md). An adapter may preserve
representation metadata in its codec, but it may not weaken that matrix.

Avro union branches and Arrow union type codes are explicit
discriminants. They project to a Rastok tagged union whenever their
identity cannot be recovered from pairwise-disjoint structural types.
The projection therefore preserves the selected branch even when two
payload schemas happen to have the same shape. Avro's branch index and
Arrow's dense-versus-sparse layout remain codec/representation facts;
they are mapped to the logical discriminant rather than embedded as a
second value model.

JSON values do not lose access to unions merely because `json!` first
produces `variant`. A typed JSON Connector, a declared port constraint,
or `as TargetUnion` validates the value against the target union. A
configured discriminator selects a tagged case. Without one, exactly one
structural branch must conform: zero matches is a type error and several
matches are an ambiguity error. There is no first-branch-wins rule and no
fallback to `variant`.

Arrow dictionary and run-end encodings, Avro container compression and
the dense/sparse choice for Arrow unions are internal representations,
not logical types. A dictionary with a schema-known closed value set may
project to an `enum`; otherwise it projects to its decoded value type.
An extension or recursive external schema outside the supported v1
profile is refused with its path and reason. It is never silently
flattened to `array<byte>` or `variant`.

Schema translation lives at std/Connector boundaries. The no_std core
owns only the canonical `DataType` and `Value` algebra; it does not depend
on Avro, Arrow or JSON Schema libraries.

## 3. Inference is not dynamic typing

A source annotation is optional where the graph supplies enough
constraints:

```rastok
output result
output result: Customer
```

The compiler may use internal type variables while solving the graph,
but a validated plan contains only effective resolved types. These
states are deliberately distinct:

```text
annotation omitted  != variant
unsolved type        != variant
type error           != variant
```

An exact source annotation is a public constraint. The resolved plan
therefore records both the effective type and whether the constraint was
declared or inferred; it never represents “no effective type” with an
`Option<DataType>`.

An explicitly typed immutable binding keeps its declared type at every
read, even when its initializer has a more specific type. For example,
`val seven: decimal = 7u` is a `decimal`; `val seven = 7u` is a `uint`.

Every Node has typed input and output ports under this one mechanism.
`in`, `out` and `err` are conventional default names, not another port
category. Connector contracts conventionally use `exit` for the terminal
outcome of one admitted call. A contract may add any number of other
outputs (`rejected`, `audit`, ...), all judged by the same conformance
relation.

The convention does not allocate ports. An Operator with no declared,
handled, emitted or wired `err` has no `err` row in its effective table. For
a simple Operator, `in: I` and `out: R` approximate `I -> R`; adding and
explicitly emitting `err: E` approximates `I -> Result<R,E>`. The value `E`
is ordinary domain data. This analogy does not impose mutual exclusion or a
single emission on a general multi-output handler. Pure evaluation or machine
faults are not payload types, do not select `err`, and commit no transaction;
they leave the graph through the supervision API. An anticipated dynamic
rejection must be modeled in the graph, usually by checking/narrowing and
emitting the declared domain case.

The `exit` convention preserves the original typed-error requirement while
removing its special channel: terminal error codes are tagged-union cases on
`exit`, next to successful or neutral terminal cases. For `Process`,
diagnostic bytes remain ordinary values on `err`; this connector-specific
meaning does not turn every Operator `err` into stderr.

### 3.1 Call exit is not instance stop

The scopes are nested but distinct:

```text
Node definition
  -> logical Node instance*              ended by stop
       -> Connector call*                 ended by exit
            -> out* + err* + one exit
```

A Node instance may run several calls, including concurrent ones when
its resolved concurrency policy permits it. Their outputs carry call identity
and the owning instance generation needed for causal correlation. `exit` is
the terminal barrier for one call: no output for that call may follow
it. `stop` begins closure of the current Node instance. Closure must
refuse new calls and settle every admitted obligation by draining or
cancelling it under a bounded declared policy; it cannot substitute one
instance lifecycle event for the calls' individual `exit` values.

Framing controls how bytes become values; publication controls when those
values become visible. A line-framed stream may therefore emit many envelopes
on `out` or `err`, whereas an on-exit policy may commit the ordered emissions
with the terminal `exit`. A collector may aggregate them, but only under an
explicit bound. These choices do not change the logical port types or the
one-exit-per-call invariant.

The H2 network sheets are an explicit contrast. Their `json | string | bytes`
codec selects `variant | string | array<byte>` for both `in` and `out`, and one
complete HTTP body or WebSocket message is one value without line framing.
They declare no `err`: usable HTTP bodies stay on `out`, while protocol and
transport termination is a case of the connector's tagged `exit` union.
Lossless HTTP fields live in metadata as `map<string,array<array<byte>>>`; the array
preserves repeated-value order and avoids pretending every valid field value
is UTF-8.

## 4. Parametric Connector contracts

A resolved type is concrete **for one Connector instantiation in one
validated plan**. A Connector sheet need not be permanently
monomorphic. Its port rules may be:

- a fixed logical type;
- a type variable inferred from an attached edge;
- the same type as another port;
- a type selected by a mode or attribute;
- a variable constrained by a codec capability.

Examples:

```text
Process(codec = lines) : in string, out string (0..n emissions)
Process(codec = jsonl) : in T where JsonEncodable(T), out variant (0..n emissions)
Process(codec = bytes) : in bytes, out bytes (0..1 emission)
Kafka(schema = OrderV2) : out OrderV2
File(codec = parquet, schema = Row) : out array<Row>
```

The compiler resolves these rules and stores the effective port table in
the plan. The runtime never consults the compiler's `Registry` and never
silently invents a conversion.

A codec changes representation at a boundary. A change of logical type
is an explicit Operator. Connecting `OrderV1` to `OrderV2` without an
adapter is a type error even when a mechanical migration could be
guessed.

`JsonEncodable(T)` is checked, not assumed. A JSON-encoding input
(`codec = json | jsonl | ndjson`) refuses at check with `E-TYPE-INVALID`
when the resolved type of an attached producer contains, at any depth,
`array<byte>`, a temporal type (`duration`, `timestamp`, `date`, `time`,
`timestamp_ntz`, `interval`), `uuid`, a map whose key is not a string, or a
tagged union. The diagnostic names the first offending field path.

A `variant` producer is always admitted: `variant` is what a JSON codec
carries, and check cannot see the value behind it. Routing or forwarding
a `variant` does not read it ([envelope.md](envelope.md) §5.1); the
encoding boundary does, and judges the value at execution.
A value read from JSON always has a JSON form. A value built in the
graph and converted with `as variant` may not; the exchange then ends
without sending that value, with the refusal its own Contract declares for
a value it cannot encode. No Contract gains or renames a terminal case
for it.

### 4.1 Explicit JSON response types in M1

D-2026-09-16-1 admits `output out: Response` inside HttpClient when
`codec = json`. It refines that existing output, not the input, terminal or
port inventory. The candidate Contract's resolved port and annotation tables
retain the schema; no separate mapping language is involved. Omission keeps
the previous `variant` output and its identity.

The codec reads exact JSON values, then associates object members with closed
struct fields by name, recursively. The supported schema includes arrays,
string-keyed maps, enums, exact integers/decimals, `decimal`, string, bool, null,
`variant` and nullable forms. Integer widths and decimal precision/scale are
checked without rounding. All declared fields must exist, including nullable
fields; extra fields refuse. A declared UTC timestamp reads a JSON string in
the same UTC spelling as `timestamp(s)`, with a trailing `Z`. An invalid
date, offset or local time rejects the whole response. A nullable timestamp
also accepts JSON null. No date is inferred from an untyped string. Other
temporal types, bytes, floats and tagged unions still lack a JSON decoding
profile. Such a target refuses at check, as do output refinements on
the other M1 codec profiles.

A declared or OpenAPI-derived schema is an expectation, not proof that the
remote API complies. Invalid JSON or an incompatible actual body produces
the existing `DecodeFailed` terminal, with no partial response or fabricated
measurement. A valid decoded 500–599 still produces its typed `out` and
`ServerError`. Deserialization precedes the retained completion and Retry disposition.
The Lab supplies typed responses; the Execution rejects malformed native completions
before journalization rather than repairing them. No general serializer,
OpenAPI fetch at runtime or wire-schema negotiation is introduced.

**Explicit opt-in:** D-2026-09-17-1 defines the executable
[`json_profile = projected`](../architecture/openai-responses-hydration.md#4-limited-projected-profile)
for typed HttpClient JSON responses. It omits extra struct members and
normalizes absent nullable members to null, while required or mistyped values
still refuse. This is a codec projection, not a change to ordinary closed
structs or the strict default above. Its loss of extra members and of the
absent/null wire distinction is explicit.
Only a declared struct output on HttpClient with `codec = json` admits this
plan-time attribute; unknown profile values and other combinations refuse.
Arrays and maps recurse into their declared values; map keys and `variant`
subtrees are retained. The complete JSON reader still checks omitted members
for malformed syntax, duplicate keys and numeric bounds. Source, independent
plan, physical-codec, Retry and prefix-replay evidence is tracked in the
[profile ledger](../architecture/openai-responses-hydration.md).

## 5. Values, expressions and narrowing

For `as? T` with a closed struct target, a struct and a JSON object are
checked field by field. Each numeric field must fit by the lossless
conversion rules. A missing, extra or incompatible field yields null.
This is a conversion, not a change to the `is T` predicate.

There is one materialized `Value` domain conforming to `DataType`.
Expressions operate directly on those values; an evaluator may carry an
internal lazy payload witness, but that witness is not a serializable
logical value.

`variant` and tagged unions require checked narrowing. The common
surface is `is` for a predicate/narrowing guard and `as` for an explicit
checked conversion whose success is proven. `as?` returns an optional for
an unproven narrowing. The [absence rules](expressions.md#15-absence) cover
member and index selection, conversions and default values. No field
access may make an implicit dynamic cast.

Tagged-union construction is a general value form, not an error-only
syntax:

```rastok
exit = Exited { exit_code = 0, signal = null }
```

The same constructor may target any compatible port, state cell or
field. A contextual write to a union performs its one legal wrapping at
check/lowering time: for example, `out = 5` targeting `int | string` records
the `int` branch, and `signal = null` records the null branch of `int?`.
The checker refuses zero or several matching branches with `E-PORT-TYPE`.
The Execution and Connector Drivers never infer, repair or re-index a union
discriminant; their final conformance gate only verifies the already wrapped
value. An already wrapped structural union may cross an ordinary edge only
when source and target have the identical resolved union type; conversion to
a different union is explicit `as`. `err = value` is consequently an ordinary
port emission.

`Case { ... }` occupies one complete host value position. The parser records
the shape without consulting a type registry; the checker resolves the case
from the typed destination or, without one, from exactly one explicitly
declared named union in the compilation unit. Implicit standard types do not
add cases to that untyped search: use a typed destination or declare a local
alias to provide the context. Reusing a case name across unions is legal, but an
untyped construction is then ambiguous and must acquire an explicit typed
destination. Payload fields are closed, unique and canonicalized by name.
This constructor does not revive old configuration initializers: an obsolete
initializer with no genuine tagged-union context retains its migration.

## 6. Schema evolution and explicit adapters

`meta.sys.graph_version` selects a retained manifest row containing the
schemas needed to decode that build's envelopes. During a rolling
upgrade, envelopes from several graph versions may coexist and remain
decodable.

Changing a schema never rewrites an old envelope in place. An explicit,
typed Operator performs the migration and emits a new envelope:

```text
Envelope<OrderV1, graph_version=41>
             -> UpgradeOrderV1ToV2
             -> Envelope<OrderV2, graph_version=42>
```

The new envelope names the old one through normal lineage, and the
transaction is journaled like any other transformation. An IDE may
generate an adapter skeleton, but the resulting RKG remains visible,
checked and reviewable.

This schema adapter is distinct from:

- a package-format reader (the [current format](identity.md) rejects other `.rkp` versions rather than
  translating application schemas);
- an internal representation codec;
- a journal-format decoder.

Migration of an existing journal onto a modified graph remains deferred;
until its execution contract lands, replay across unequal semantic
hashes is a typed refusal, never an implicit application of a shim.

## 7. Data classifications are a side-table, never another type algebra

M1.8 allocates sensitivity, secret, personal-data, quantity and monetary
interpretations under [D-2026-08-30-1 and D-2026-08-30-2](decisions.md).
D-2026-09-18-1 gives numerical `@measure` exactly `id` and `unit`;
currency units such as `"USD"` need no special annotation. `@cost` and the
former currency/basis arguments are retired.
These interpretations do not create logical scalar or composite
types and do not affect ordinary assignability. Their resolved meaning lives
in a sparse canonical `SchemaPath -> AnnotationSet` table beside `DataType`.
Policy-aware propagation and sink checks are separate judgements.

The annotation table is absent/empty for an unannotated schema and therefore
adds no recursive wrapper to this type tree. A struct containing an amount
annotates its numerical field; there is no special Money-shaped target or
new `DataType` family. The source form, path vocabulary, propagation rules,
secret boundary and observation semantics are normative in
[observability.md](observability.md). The plan package carries the
sparse table beside every owning schema without allocating a `DataType` tag.
Registry-free validation resolves each path against that adjacent type and
independently derives effective resolved-port policy from raw declarations and
canonical operations. A3/A3.1 execute confidentiality, personal-data and
accounting policy without rewriting a derived verdict into source authority.
A4 admits personal data only with an attested run-scoped privacy profile.
Unused aliases may describe `@secret`, but every source-executable use refuses
at check until field externalization exists; decoded or forged packages retain
the Execution refusal. `secret()` references at declared Driver settings are
deployment bindings, not classified payload values.
