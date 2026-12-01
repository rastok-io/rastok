# Rastok expressions and tagged frontends

> **Status: normative and executable through M1.3 B9.** The
> executable module is `expr` and consumes core `DataType`/`Value`. Its
> `is`/`as`, closed-struct and tagged-constructor trees execute, are
> type-checked, and travel in the plan with their resolved targets. The
> `IDENT!` frontend surface and full JSON-value reader described below are
> executable. M1.7's temporal prerequisite adds the transaction-context
> function `now()` without changing the expression transport. A `variant` must be
> narrowed before member or index access. M1.8 A4 additionally recognizes the
> exact root boot references `env()`/`secret()` at two declared HttpClient
> settings; they are categorical references, never evaluator calls.

Rastok has an intrinsic, pure expression language. Its syntax and much of
its operator semantics are inspired by CEL, and the compatible core stays
differentially tested against cel-spec. CEL is an oracle for that shared
subset, not the owner of Rastok's payload types or values.

## 1. Expression contract

An expression:

- is pure and deterministic;
- terminates under a declared structural/cost bound;
- has no ambient environment, filesystem, network or randomness;
- may observe only the explicit, transaction-fixed civil time through
  `now()`;
- reads only names present in its compile-time signature;
- is checked against the logical [`DataType`](types.md) domain;
- evaluates to the one Rastok materialized `Value` domain.

The admitted CEL-compatible core includes literals, paths,
member/index access, optional access and default, arithmetic, comparisons, short-circuit logic,
ternary expressions, lists, maps and the existing bounded functions.
`x in items` tests whether an array contains an element equal to `x`.
`k in entries` tests for a map key, not a map value. Both return a boolean;
an empty collection returns false. A known incompatible operand is refused
at check. A literal uses the declared element or key type: `"été"` fits
`string(3)` in either position. Membership binds at the comparison level
and introduces no name.
Strings have three boolean member functions: `contains`, `startsWith` and
`endsWith`. The receiver and the argument must both be strings.
Member selection does not require a binding. A computed receiver is
evaluated once; selecting its declared field gives the same value and type
as naming the receiver in a local `val` and selecting the field there.
The selection does not prove that an earlier index or narrowing succeeds.
Rastok-owned extensions include exact `decimal(...)`, canonical
the rendering domain of `string(...)`, checked `as` and optional `as?`,
type/case tests through `is`, structs, tagged unions and the
Arrow-anchored logical types.

Comparisons consume the selected logical values, whether the operand was
already materialized or loaded from an input payload. For a null optional
input, `data == null` is true and `data != null` is false, just as for an
optional struct field or state cell. This also applies inside collections;
it does not remove retained union branches from stored values or type tests.

Equality in the `decimal` domain compares exact mathematical values:
`7`, `7u`, `decimal("7.0")` and `decimal("7.00")`, read as `decimal`,
are equal. The same rule applies to elements, fields and map values at
that type, and to Lab expectations. It never converts through a binary
float. `!=` is the complement of `==`. Comparison does not change the
stored value: `string()` keeps the received scale, a declared
`decimal(p,s)` retains its scale, and map keys keep their canonical identity.
Two declared decimals at different scales compare by value in their common
type. For example, `19.90 == 19.900` for operands declared at scales two and
three, respectively. Equality compares exact numbers without requiring a
fixed-scale coefficient wide enough to store both domains.

In a `variant`, signed and unsigned integers and exact decimals compare by
value. A binary float compares with an exact number through its shortest
decimal rendering. Thus `0.1` compares equal to `decimal("0.1")`, but
`0.1 + 0.2` does not compare equal to `decimal("0.3")`. Two binary floats
use floating-point equality; NaN is not equal to anything.

The empty map spelling `{:}` is an expression atom wherever a map literal
is admitted, including function arguments and nested collections.
`size({:})` evaluates to zero, just as `size([])` does. The host value
spelling `{}` remains an empty struct, not an alternative empty map.

Every divergence from the CEL-compatible core is named and tested. In
particular, Rastok's comments, line-bounded strings, absence rules,
narrowing and type domain are not described as upstream CEL behavior.

`instance` is a reserved contextual root, like `data` and `meta`. Its
currently admitted member is `instance.key`, available only while checking or
running a Node that declares `instance.key`. It denotes that owner's local
selected key; it never searches an ancestor and never becomes null. An
enclosing Graph passes such context to descendants through an immutable
lexical `val`. An assignment under `instance` refuses at check.

Expression availability is phase-checked. The target phase model gives
unit/App boot `val`s and effective settings bound at boot exact `env()` /
`secret()` references. M1.8 A4 executes only the declared HttpClient URL and
bearer settings; unit/App boot values and all other boot consumers refuse by
name. Outside those settings, `env()` and `secret()` are recognized reserved
boot functions whose diagnostic names the compatible site; they are never
misreported as unknown expression functions. A Node-level per-instance
`val`, or an effective Connector setting bound at the instance site, may use
enclosing immutable bindings and that owner's local key but not `data`, `meta`,
or `var`. Handler expressions have their ordinary transaction bindings;
invocation-site Connector settings use their declared request/call signature.
A contract declares the latest permitted site, while checking selects and the
plan transports the earliest actual site at which the expression closes. A
plan-shaping contract attribute permits only the plan site and cannot become
dynamic by spelling.

### 1.1 Compatibility oracle and divergence ledger

The differential harness pins dev-only `cel-interpreter = 0.10.0` with
default features disabled. It compares independent parse/evaluation results
for literals, integer/unsigned/double arithmetic, string concatenation,
comparisons, short-circuit boolean logic, ternaries, indexing, array and
map-key membership, and `size`. Rastok's ordinary unit and conformance tests remain the authority;
the oracle detects accidental drift only in this named common subset.

| Surface | Relationship to CEL | Rastok authority |
|---|---|---|
| string substring, prefix and suffix tests | same spelling and Unicode scalar comparisons | D-2026-11-28-1 |
| literals/operators/ternary/list/map/`size` in the harness | differentially equal | pinned oracle test plus Rastok tests |
| typed numeric literal operands and numeric peer types | Rastok extension: for example `1u + 1` and mixed-width conditional arms; a declared numeric result checks each member directly | D-2026-11-29-1; outside the differential subset |
| `//` comments and ordinary string escapes | compatible subset, with Rastok's line boundary made explicit | lexer and recovery tests |
| `/* ... */` comments | Rastok extension | shared `trivia` recognizer |
| `decimal(...)`, `is`, `as`, named types and union cases | Rastok extensions | `DataType`, `Value`, typed narrowing tests |
| `string(x)` | CEL's name; Rastok's domain and spellings | D-2026-11-27-3 |
| `has(object.member)` | explicit final-member presence on a typed object | D-2026-09-14-3; no implicit optional access |
| `.?`, `[?…]`, `.orValue()` | CEL spellings and null conditions; ordinary nullable types, each step marked, unproven plain forms refused | D-2026-11-28-3 |
| `as?` | Rastok extension | D-2026-11-28-3 |
| `in` on arrays and map keys | same membership test | pinned oracle test and transported-plan tests |
| iteration macros, including `exists` | not admitted in this build | named compile-time refusals |
| `variant`, structs, enums and structural/tagged unions | Rastok payload semantics, not CEL types | [`types.md`](types.md) |
| `%` on binary floats | Rastok extension | floating remainder evaluation and transported-plan tests |

Floating `%` evaluates the remainder with a quotient truncated toward zero.
For finite operands and a nonzero divisor, its magnitude is smaller than the
divisor's and its sign is the dividend's, including signed zero. A zero divisor,
an infinite dividend or a NaN operand yields NaN; a finite dividend with an
infinite divisor is unchanged. Each `float` operation, including remainder,
produces the nearest binary32 result before the next operation. A `double`
operation uses binary64. Neither rule adds arithmetic on exact decimals.

`cel-interpreter` is a test-only dependency: it adds 38 package entries to the lockfile,
none to runtime or no_std builds. The repository previously had no
independent expression evaluator, so self-tests alone could not provide the
differential capability. The crate is exact-pinned and MIT licensed; the
exit strategy is this versioned source corpus plus a replacement oracle
adapter, with no production API or package-format consequence.

`string(max)` constrains character count, not syntax. MIME validation belongs
to the reserved external Content-Type, not to a string conversion.

Inside a positive struct type test, reading a declared field retains its
type when the field is used to build a new struct.

An optional collection destination supplies its member types to the
list or map literal in a conditional with a null alternative. The
selected branch enters the optional type.

### 1.2 Transaction time

`now()` returns the civil timestamp `origin + logical instant`. It is a
context function, not an evaluator primitive that reads the host clock:

```rastok
on in {
  val observed = now()
  out = { first = observed; second = now() }
}
```

Both calls above are equal. The Execution fixes the value before guard selection and
keeps it unchanged until the firing either commits or faults. A hosted runner
records one civil origin and supplies monotonic elapsed time on the relative
logical timeline; a Lab controls the same value with its origin and `advance` steps.
The resulting transaction seals the observation in the journal, so replay
does not read either clock again.

The name is intentionally unavailable in plan, boot, owner, instance-key and
Connector-setting expressions. Bare `now`, `now(args)` and user bindings named
`now` refuse. Programs that need one-shot or periodic events rather than an
observation in an already-running transaction use the `Timer` Connector;
civil schedules use `Calendar`.

### 1.3 Member presence

`has(object.member)` tests a member without reading its value. The object must
already be a string-keyed map or closed struct. Missing is false; present null
is true. A value's type still requires `is`; presence is not a cast or proof
that usage is numeric. Receiver evaluation errors remain errors, so nested
optional members need explicit guards on their parents. Only dotted selectors
are admitted; `has(value)`, multiple arguments and indexed selectors refuse.
Presence does not prove a later map lookup. Use optional access to read and
test in one operation.

The parser lowers this spelling to a Call with the receiver and a literal key.
The evaluator reads the receiver once and tests membership. This also permits
pure `val` constants without eagerly evaluating the missing final member.
Policy taint from the receiver follows the boolean result, including control
flow; no sensitive-presence side channel is exempted from redaction.

### 1.4 Rendering a value as text

`string(x)` is pure in every expression phase. The argument's checked type
determines the spelling; it is not a debug printer or a JSON serializer.

| Argument | Result |
|---|---|
| `string`, `string(max)` | The string itself |
| `bool` | `true` or `false` |
| Signed or unsigned integer | Base ten, with a minus sign only for a negative value; no suffix or leading zeros |
| `decimal`, `decimal(p,s)` | At nonnegative scale the canonical JSON decimal, including trailing fractional zeros (`2.50`). At negative scale the coefficient followed by `e` and the positive exponent (`1e20`), preserving the carried scale |
| UTC `timestamp` | RFC 3339 with `Z`: `2026-01-05T08:30:00.25Z` |
| `duration` | Signed seconds followed by `s`: `60.001s` |
| `enum` | The declared symbol, with its case preserved |
| `float`, `double` | The shortest decimal spelling that reads back at the declared width, without exponent or chosen precision; `NaN`, `inf`, `-inf` for nonfinite values |

A computed `float` already has binary32 precision when rendered, emitted or
compared. A `float` of 0.5 divided by a `float` of 5 renders as `"0.1"`.

Timestamps and durations omit a zero fraction and drop only trailing
fractional zeros. For every duration, `duration(string(d)) == d`.
`duration` reads each component in `ns`, `us`, `ms`, `s`, `m` or `h`
as an exact number of nanoseconds before adding the components. For example,
`4.1ms` is exactly `4100us`, and `1m4.1s` is exactly `64100ms`. A
component with a nonzero fraction of a nanosecond refuses at check for
a constant and yields `null` for a runtime string. It never rounds.

For a number produced by `decimal`, `decimal(string(n)) == n`. For a
declared decimal type such as `type Price = decimal(5,0)`, the law is
`(decimal(string(x)) as? Price) == x`: the type belongs to the declaration,
not to the string. A price of 42 renders as `"42"`; `decimal("42")`
alone reads an integer. For renderable UTC instants, `timestamp(string(t)) == t`.
A UTC year outside 0001 through 9999 faults at evaluation.
An optional or `variant` must be narrowed first. Other types,
including composites, refuse at check; `as` and `+` do not convert to text.

### 1.5 Absence

| Form | Operand | Result | When it is absent |
|---|---|---|---|
| `e.?f` | Optional struct declaring `f: F` | `F?` | The receiver is null |
| `e[?key]`, `e.?key` | Map, possibly optional; dot names a string key | Optional map value | Null receiver or missing key |
| `e[?i]` | Array, possibly optional; integer index | Optional element | Null receiver, negative index or index beyond the last element |
| `e as? T` | A value on which `is T` is permitted | Optional `T` or optional case payload | Ordinary type or case mismatch |
| `e.orValue(d)` | `e: T?`; both choices must fit a declared numeric destination. Without one, the default must fit `T` or share a numeric type with it. | The declared numeric result if supplied; otherwise `T` or the common numeric type | Never; the default is evaluated only if `e` is null |

Mark each step that can lose the value: `rows[?i].?name`. There is no
extra absence layer for an already nullable field. Reading a
`map<string,variant>` with `m[?k]` gives a `variant`: the stored value
when present and null when missing. This does not make `variant?` a legal
declaration. Use `(m[?k] as? string).orValue("missing")` for a string default.
A plain index or map
lookup requires a successful lookup on plan constants. A plain `as T`
needs assignable types, a successful constant conversion, or a positive
`is T` fact for this path. An index bound or `has` guard does not prove a
lookup. A required read of a declared nonoptional struct field needs no
mark. A mark on that struct or a default on a nonoptional value refuses.
A graph `val` of a closed struct type keeps its declared field types in
a fallback, a direct emission such as `out = d.a`, and an expression.
This includes nested fields and empty typed collections; the package
reader need not infer the element type from an empty value.
An integer fallback literal takes the present type if it fits: for
`array<uint>`, `xs[?0].orValue(3)` has the same plan as the spelling with `3u`.
For a Connector invocation setting, the types of all producers of its
input may also prove `data as T`. Every incoming route must carry a type
assignable to `T`; one unknown or incompatible producer defeats the proof.

`timestamp`, `duration` and `decimal` return an optional
for a runtime string. Malformed input yields null. A constant string is
checked immediately, even in a handler: success keeps the nonoptional
type and malformed text refuses. Division by zero, overflow, an ambiguous
conversion or a malformed discriminator are still evaluation faults, not
absence. See D-2026-11-28-3.

## 2. A tagged frontend is not an expression keyword

Any value whose bytes belong to a dedicated reader or compiler uses one
surface:

```text
tagged_value ::= IDENT "!" frontend_args? frontend_payload
```

The bang is lexically adjacent to the name; trivia between them is a syntax
error, not an alternative spelling:

```rastok
json! { "name": "Ada" }
string! { verbatim text }
base64!("image/png") { iVBORw0KGgo... }
jq!(data) { .items[] }
sql!(data) { SELECT * FROM input }
starlark!(data) { ... }
```

After an identifier, the single `!` token selects the tagged-frontend
production. The parser does not need a closed keyword list or a registry
lookup to choose between a Rastok expression and a frontend. Built-in and
application-registered frontends have exactly the same syntax.

A tagged frontend occupies one complete host `value` position. It is not an
expression atom: `val x = json! 2` is valid, while
`val x = 1 + json! 2` refuses and must bind the frontend result first. This
keeps the frontend's region/framer outside the intrinsic expression parser.
Maximal munch remains lexical: `json!= x` is the ordinary expression
`json != x`, because `!=` is one token; it is never read as `json!` followed
by `=`.

The registry is consulted only after that syntactic choice, to obtain the
frontend's contract, framer/compiler and input/output type rules. The
selected frontend owns its payload bytes and returns one complete region
or one typed refusal; the host resumes after that region and never
tokenizes its interior.

The sigil answers **which frontend owns the bytes**. It does not by
itself solve **where the region ends**: JSON is self-delimiting, while a
guest with its own strings/comments must supply the registered framing
contract chosen in the guest slice.

## 3. Built-in readers and guests

The common syntax does not erase semantic distinctions:

| Frontend | Kind | Logical result |
|---|---|---|
| `json!` | data reader | `variant` |
| `string!` | verbatim reader | `string` |
| `base64!` | binary reader | `array<byte>` |
| `jq!` | pure guest compiler | normally `variant -> variant` |
| `sql!` | pure guest compiler | relational view over `array<struct>` |
| registered name, e.g. `starlark!` | contract-selected frontend | its declared input/output types |

`asset(...)`, `duration(...)` and `decimal(...)` remain ordinary
expression constructors: they take ordinary arguments and do not hand a
source region to another parser. `nothing` remains a structural host
word, not a frontend.

Frontend names are not reserved as identifiers. `val json = 1` and
`json! 1` are unambiguous programs.

## 4. Full JSON values return

The bang removes the ambiguity that previously forced JSON to object and
array documents. `json!` accepts every JSON value:

```rastok
json! { "name": "Ada" }
json! [1, 2, 3]
json! "Ada"
json! 42
json! -19.5
json! true
json! false
json! null
```

Every spelling above has static type `variant`. The untagged Rastok
literal keeps its static type:

```rastok
42             // int
"Ada"          // string
json! 42       // variant containing a JSON number
json! "Ada"    // variant containing a JSON string
```

The house JSON reader consumes exactly one value and reports its end.
Trailing non-trivia before the host position's terminator is a JSON
diagnostic, never a continuation in the expression language. Duplicate
keys refuse. A number in `json!` takes the first lossless carrier among
`long`, `ulong` and `double`; a token none of them can represent is refused.
A local `val` initialized with `json!` keeps the type `variant`. Testing or
converting it has the same meaning as testing or converting a `variant` input.

## 5. Narrowing

The expression language must be able to consume the types the envelope
system defines. `is` tests a logical type or tagged-union case and makes
the successful branch narrowable; `as` requests a checked conversion:

```rastok
on exit where data is Exited {
  out = data.exit_code
}

val customer = data as? Customer
```

The implemented minimum is deliberately small and deterministic:

- `is T` returns false for an ordinary non-match, but ambiguity or malformed
  discriminator configuration is a typed evaluation fault;
- `as T` requires a proof (§1.5); `as? T` represents an ordinary mismatch as null;
- between numeric types, a checked conversion preserves the value. A float
  accepts the exact binary value, or a value whose shortest rendering at
  the target width denotes the same decimal number as the source. A
  literal may also first fit binary64 by either rule if that binary64
  value converts exactly to the target width.
  From a float, its shortest rendering supplies the exact value. Thus a
  `double` of 7.5 does not enter `int`, but a `double` of 0.1 enters
  `decimal` as 0.1. NaN and infinity enter only floating types. With a
  numeric carrier in a `variant`, `as? T` uses this conversion: a JSON
  integer seven becomes 7.0 under `as? double`. An `is T` test still
  tests the carried type without converting the value;
- structural unions require exactly one conforming branch and record its
  canonical branch index;
- a fixed decimal target rescales integer or exact-decimal carriers to its
  declared scale without rounding; padding zeros is exact, removing non-zero
  digits or exceeding precision is `NoMatch`;
- structural unions can widen when every branch has a receiving branch.
  Prefer the exact type, then a previously admitted branch, then a unique
  new widening. Store the index in the target union; do not copy an index
  from a different union;
- after a successful narrowing, expression operators consume the selected
  structural value; the branch index remains present in the materialized
  `Value`, journal and identity and is never discarded at those boundaries;
- tagged unions preserve their case name; an untagged variant needs an
  explicitly resolved discriminator before it can become one;
- for an optional tagged union `Event?`, `value is Event` tests presence:
  any present case matches and null does not. `value is Opened` tests that
  case, also returning false for null; its payload is checked against the
  declared case, including during independent plan validation;
- a positive `is` fact narrows the right side of `&&`, the true branch of a
  ternary, and the body of a guarded handler. The arm of a closed `match`
  supplies its selected case. No negation/disjunction
  inference is invented. A narrowed path is usable wherever a path is
  read in its scope, including as the operand of another `is`.

Narrowing is a value operation, not only a typing fact: where a narrowed
path is read as a value, the checker stores the corresponding resolved
`Expr::As`, so the evaluator yields the selected branch and never the
enclosing structural union. A fact holds until its path is written: an
assignment to a narrowed state cell, or to a cell the narrowed path
starts with, ends the fact for the statements that follow, whatever
value is assigned. A later read sees the declared type again. Check and
execution cannot disagree on a narrowed read.

Structural reads also apply this rule to a lazily loaded input or a local
copy of it: member access, indexing and `has` consume its selected value,
just as they do for a state cell. Loading the payload does not end that
resolution early at a retained union branch. Carrying a value without
reading its structure remains lazy; `is` and `as` retain the branch witness
needed to test or convert its type.

A closed `match` over a tagged union keeps the selected value tagged. In an
arm selecting one case, member reads on the matched path expose that case's
payload fields, while reading the whole path or emitting `.` preserves the
case and its payload. An arm selecting several cases exposes no case-specific
fields, and a computed scrutinee has no path to select. A matched `val` follows
the same rule. Writing the matched state cell, or the cell containing that
path, ends the selection for subsequent statements.

Named aliases are expanded before entering the tree, so alias spelling is
not identity. The plan serializes the resolved target and any explicit external
discriminator; it never serializes an alias name or a compiler inference
variable.

Closed structs and `Case { ... }` tagged values originate in the host `value`
grammar, not in the intrinsic expression parser. After contextual checking
they are ordinary `Expr::Struct`/`Expr::Tagged` tree nodes, so their fields use
the same evaluator, constants and narrowing operations. Likewise, implicit
construction into a structural union is stored as an explicit resolved
`Expr::As`; the expression engine executes a decision already made by the
checker. The plan gives these constructor nodes and `is`/`as` one canonical
representation.

When an inferred closed struct enters a declared struct type, contextual
construction also wraps fields whose destination is optional or another
structural union. This applies to a struct read from a binding as well as a
written constructor. The source binding keeps its inferred type; only the
destination construction changes. Existing resolved union fields retain
their branch indexes.

Member and index access on `variant` refuse at expression check. A positive
`is` fact or explicit `as` must first expose a precise struct, map, array or
union branch; no runtime lookup restores the old dynamic shortcut. The
`meta` root is not an exception for payloads: its temporary expression
binding is checked afterwards against the sealed `sys`/`app`/`ext` metadata
grid, which is a distinct statically validated namespace. `decimal(...)`
produces the one exact Rastok decimal value and its transported result type is
canonical `decimal`.

## 6. `@` belongs to schema annotations, not expressions

M1.8 allocates `@` to the closed schema-annotation grammar in
[observability.md](observability.md). Annotation arguments are named plan
constants, not Rastok expressions: `data`, `meta`, `var`, `now()`, `env()` and
`secret()` are not evaluated inside them. Tagged frontends continue to use
`IDENT!` exclusively. An `@` encountered inside an expression remains an
expression/lexical refusal; it never invokes annotation parsing.
