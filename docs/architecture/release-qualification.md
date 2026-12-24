# Release qualification

> This is the single inventory of evidence deliberately kept outside the
> hermetic Rust workspace gate. A milestone report may link here, but may not
> silently omit an open row or turn it into a product-readiness claim.

## Executed on the reference host

| Surface | Independent implementation | Evidence | Last result |
|---|---|---|---|
| HttpClient HTTP/1.1 | Caddy 2.11.4 | [`spikes/http-interop`](../../spikes/http-interop/) | `CADDY_HTTP1_CLIENT_OK` — rerun 2026-09-07 |
| HttpClient HTTP/1.1 | NGINX 1.31.4 | [`spikes/http-interop`](../../spikes/http-interop/) | `NGINX_HTTP1_CLIENT_OK` — rerun 2026-09-07 |
| HttpServer HTTP/1.1 | curl 8.7.1 | [`spikes/http-interop`](../../spikes/http-interop/) | `CURL_HTTP1_SERVER_OK` — rerun 2026-09-07 |
| HttpServer HTTP/2 | nghttp2 1.70.0 | [`spikes/http-interop`](../../spikes/http-interop/) | `NGHTTP2_SERVER_OK` — rerun 2026-09-07 |
| WebSocketServer HTTP/1.1 Upgrade | Node `ws` 8.21.3 | [`spikes/websocket-interop`](../../spikes/websocket-interop/) | `NODE_WS_OK` — rerun 2026-09-07 |
| WebSocketServer HTTP/2 Extended CONNECT | hyper-h2 4.3.0 + wsproto 1.3.2 | [`spikes/websocket-interop`](../../spikes/websocket-interop/) | `H2_EXTENDED_CONNECT_OK` — rerun 2026-09-07 |

These are blocking loopback probes with finite deadlines. Package retrieval is
explicit, pinned and separate from `cargo test`; it is not a hidden network
dependency of normal development or CI.

## Public destinations and opening gate

Yoann confirmed these destinations on **18 September 2026**:

| Metadata | Confirmed URL |
|---|---|
| Repository | `https://github.com/rastok-io/rastok` |
| Homepage | `https://www.rastok.com` |
| Documentation | `https://docs.rastok.com` |
| Releases | `https://github.com/rastok-io/rastok/releases` |

Both crates inherit the three standard Cargo URL fields from the workspace.
Their readmes and the root README carry the release link; the latter is
included in binary archives by the prepared artifact workflow. The repository
is to be created privately and opened only on Yoann's instruction on
5 November. The unowned bare GitHub handle is not a release destination.
`publish = false` remains in force.

**Still open:** before crate publication, `docs.rastok.com` must resolve to
usable documentation. Prefer the minimal Starlight quickstart and six gallery
chapters on 5 November, with the rest following in November. The fallback is a
301 to the actual gallery page on `www.rastok.com`, replaced by the documentation
site in November; the separate site repository must confirm that target path.
The bare `rastok.com` domain is intended to redirect with 301 to `www.rastok.com`.

This records addresses and a handoff, not live availability evidence. No DNS
change, deployment, remote workflow, push, tag or publication is performed or
authorized by this metadata preparation. The site handoff is tracked in
[`docs/site/README.md`](../site/README.md#public-destination-handoff--18-september-2026).

Private reporting and contribution controls have a separate
[owner checklist](github-opening-checklist.md). The local DCO check and
templates are prepared, not activated GitHub settings. The addresses confirmed
on 27 October for Yoann are `security@rastok.com` for security reports and
`contact@rastok.com` for conduct reports; mailbox/forwarding activation and
external receipt remain unverified. Main protection, labels and private vulnerability
reporting are unconfigured here. The full-history DCO audit identifies one
unsigned historical commit requiring a maintainer decision, not automatic
rewriting. These gates must close before public participation opens.

## Open qualification inventory

**Current Connector implementation — 22 October:** the
[T5/T9 qualification](connector-rework-qualification.md) records the module
reorganization, shared standard definitions and per-Node implementation
selection, with its actual Rust/browser/no_std gates and Cortex-M33 heap/code
measurements. Package and recording formats remain those named in
[identity.md](../spec/identity.md); no protected witness changes in the neutral
series. The separate [Process identity movement](connector-rework-identity.md)
is approved and qualified: 1,623 Rust tests, 35 browser tests, three no_std
targets and both QEMU workloads pass. Retry with recovery leaves 1,884 B
of heap and 5,124 B of code under the unchanged gates. These implementation
checks do not close the independent browser,
protocol or release-distribution gates below. Stack was not remeasured in T5/T9.

**15 October dated qualification:** package 21 and diagnostic recording 4
are described by the [Node realignment inventory](node-realignment-identity.md).
Only the package representation changes; semantic hashes, journal identities,
causal traces and recording tuples remain unchanged. The
[lot 1 qualification](node-realignment-qualification.md#lot-1-closure--14-october-2026)
records lot 1's closure: 1,591 passing workspace tests in 61 groups, no failures
or ignored tests, strict Clippy, rustdoc, three-target `no_std` and embedded
checks. The local browser pass remains separately dated in that report.
D-2026-10-14-1 resolves the depth boundary with a 256-level reader budget and
unchanged expression/type bounds of 128. The accepted level-255 combined
package uses 79,168 B of decoder stack under Cortex-M33 QEMU.
The subsequent [lot 2 qualification](node-runtime-qualification.md) closes
inspection-module separation and the shared hosted Worker with no further
artifact movement: 1,598 passing tests in 61 groups, none failed or ignored,
fmt, strict Clippy, rustdoc, 35 local browser tests, 32 other JavaScript tests
and three-target `no_std`. Both fixed embedded workloads pass again, with
unchanged heap/code measurements: echo 111,404 B / 969,012 B and Retry with
full recovery 129,188 B / 1,040,912 B. Stack was not remeasured in lot 2.
This does not qualify release archives, constitute an independent browser
review, or close any external opening gate below.

**7 October dated qualification:** package 20 and diagnostic recording 4
had one reviewed reference update in the [human-review identity inventory](human-review-v20-identity.md).
That ledger records the workspace and three-target `no_std` evidence at that checkpoint.
The final all-feature workspace run passes **1,571 tests, zero failures or
ignored tests, 61 groups**; fmt, strict Clippy and rustdoc pass as well.
Both fixed Cortex-M33 workloads pass: echo uses 112,656 B peak heap and
973,028 B code; Retry with full recovery uses 130,560 B and 1,041,440 B.
Retry's margins remain only 512 B heap and 7,136 B code. M2 must reclaim
bytes before growing the core; neither threshold has been relaxed.
This cutover does not rebuild release archives or perform a new independent
browser review. The dated artifact/browser evidence and open rows below must
not be presented as qualification of freshly published binaries.

**18 September dated qualification:** native Retry, two-field measurements
and the Responses adapter share one v19/v3 blessing, documented in the
[C4 ledger](retry-c4-qualification.md). The final ordinary workspace run has
1,545 passing tests, zero failures/ignored; earlier listener-start failures
and unchanged passing reruns remain recorded. Thirty-five isolated Chrome
tests pass. Fresh flagship stills at 0/20/34 (1352×760) and a 120-frame,
30.000-second GIF were visually inspected locally. All 27 gallery scenarios
match their goldens. This closes local implementation/fixture work, not the
independent review or release authorization below.

Both macOS release binaries and extracted crate builds are requalified;
archives and checked SHA-256 values are local under
`/tmp/rastok-m1-artifacts.orJti6/dist/`. No Linux target/container/cross-toolchain
is installed here and no remote workflow is invoked. Public URLs are now
confirmed and prepared in local metadata; their availability is an opening
gate below. The two unaided quickstart trials and independent browser review
have not been performed. The artifact builds above precede this URL-only
metadata update and are not claimed to contain it.

The 10 September M1 opening brief makes the debugger visual/interaction pass
**blocking for 5 November**. The three protocol/contribution rows are
**non-blocking, still unqualified**: they must remain disclosed in the README
and release evidence. This reclassification is not a passing result.

| Qualification | Opening gate | Required environment | Closure evidence |
|---|---|---|---|
| ngtcp2 client against live Rastok HTTP/3 server | Non-blocking; open | current C++23 compiler, nghttp3, event loop and explicit supported TLS backend | pinned command, versions and successful terminal transcript |
| Official Autobahn RFC 6455 client and server roles | Non-blocking; open | container-capable host for the maintained frozen PyPy 2 runner | client/server HTML reports linked from the release record |
| Marginal Connector implementation benchmark | Non-blocking; open | one new representative Connector after M1.6, measured from empty contract-specific module to conformance | repeatable timing and scope record in the release report |
| M1.9 hosted UI visual and interaction pass | Blocking; open | a working real-browser controller on the reference host | initial-pause/control/reconnect/reset/completed-state transcript; read-only simulation back/forward and reset-session isolation; buffered Replay at 1/4 transitions per second; mailbox/instance inspection, zoom/pan and splitter pass; keyboard pass; same-viewport 1352×760 captures at B0, B1, B8 and the completed transition plus a narrow screenshot linked from the M1.9 report |

R9 attempted the browser pass on 2026-09-07. The installed controller failed
before connection: its worker referenced an absent older browser-service module.
That R9 attempt produced no visual/keyboard evidence. The subsequent
[UX refinement](m1.9-ux-qualification.md) runs isolated headless Chrome through
real-browser tests, with keyboard checks and desktop/narrow captures. The
[independent Fable audit](m1.9-fable-ux-audit.md) then confirmed usable navigation
but found an open `advance` stepping gap and remaining graph/inspector UX work.
Neither the automated checks nor that review close the M1.9 row above.

The [2026-09-08 explanatory projection pass](simulation-debugger-explanations.md)
adds retained decision/causal explanations, timer and assertion evidence,
keyboard navigation and read-only comparisons. Its browser checks include
console errors and five examples in LIVE, HISTORY and REPLAY. The existing
authored-`advance` stepping gap remains explicitly outside this presentation pass.

The subsequent user-supplied independent retest of `ui_tour.two_tenants`
confirmed the transport vocabulary, prefix-relative Loop/delay dial, selected
match arm, causal links, scenario navigation and pending obligations (9/10).
It did not exercise a failing assertion, fresh-session `n`/`a`, or mailbox hover.
Commit `fd525d7` adds focused regression evidence for those paths and singular
transition wording; automated evidence is not a substitute for their independent
visual retest. The open qualification row remains open.

The [documentation audit](documentation-audit-2026-09-09.md) reruns the hermetic
workspace and executable examples, not the external protocol probes or a new
bare-metal measurement. It additionally identifies a pre-release checker/core
productibility defect for bounded-join expiry. The
[opening correction and its regression evidence](opening-showcase.md) track
its closure separately; the otherwise green audit tests did not waive it.

Public Internet probes remain scheduled canaries, never replacements for these
local qualifications. The gallery, website and demonstration are M1
deliverables tracked by the roadmap rather than protocol-conformance evidence.

### 10 September local continuation

The two HTTP/3 workspace probes were reproduced failing on a host resolving
`localhost` to IPv6 first while their fixtures listened only on IPv4. Their
listeners now follow the same local resolution as the client. Both focused
probes pass with DNS-name certificate verification still enabled; no physical
Driver, TLS policy, semantic Contract or golden changed. This corrects local
test setup, not ngtcp2 qualification or a claim of multi-address connection
fallback in the Driver.

The isolated Chrome harness passes 30 tests, including all six webhook
scenarios in LIVE, HISTORY and REPLAY with exact costs and no email or bearer
disclosure. Fifteen layout and three editor lexical tests also pass. The
integrated browser still fails before connection, so its independent pass
remains unclaimed. The flagship's initial captures exposed crowded titles,
badges and labels. A rendered-geometry regression reproduced 23 text overlaps
before correction. Separate scope bands now reuse rank columns, text and
badges have reserved space, and the actual cubic curves avoid label/header
obstacles. The rebuilt binary passes the new regression at transitions 0,
1, 8 and completed at 1352×760, plus narrow width: interface-sized titles,
no overlapping text or curves crossing labels, the full desktop graph in its
canvas, and HISTORY clear of zoom controls. Four-digit mailbox badges have a
separate layout regression. The captures were visually rechecked locally;
they remain diagnostic, not approved publication assets. Evidence:
`/tmp/rastok-graph.IgAGKl/browser.log`, `layout-editor.log` and
`screens/webhook-geometry-{initial,1,8,completed,narrow}.png`.
The independent browser audit, the remaining controller granularity gap,
approved captures and GIF were still open at that checkpoint; these totals
did not waive those gates.

### Publication assets — 14 September

The three real flagship PNGs and 30-second GIF now live in
`docs/site/assets/` and are linked from the chapter and README. They show
`webhook.timeout_then_success`, 1352×760, transitions 0, 18 (pending delay),
and 29 (success after two applications). The machine-readable capture manifest
maps all 120 GIF frames to retained prefixes; `ffprobe` verified 30.000 seconds.
All three PNGs were visually inspected locally. Reproduction:

```sh
RASTOK_PLAYWRIGHT=/path/to/playwright \
RASTOK_CHROME=/path/to/chrome \
RASTOK_UI_ASSETS=/path/to/an/empty/output-directory \
node crates/rastok/src/ui/capture-showcase.cjs
```

This uses installed browser/FFmpeg tooling, not a frontend dependency or an
independent audit. The in-app browser provider was unavailable; the repository's
headless Chromium path produced these assets. Yoann's publication review and
the independent browser/controller gate remain distinct and open.

The gateway/documentation follow-up passes **31** local Chrome tests,
**15** SVG/layout tests and **5** editor tests (three lexical, two real
TextMate/Oniguruma). The new gateway is exercised in LIVE, HISTORY and REPLAY
without a process or model invocation. This is automated local evidence, not
the separate independent audit. Its batch/step regression additionally compares
complete canonical journals, including resident multi-frame replies.

### Fine-grained stepping and local release preparation — 14 September

The six remaining implementation/UX items from the 7 September audit now
have local regression evidence: resumable logical-time advance, original
App-output inspection, previously qualified graph spacing, folded envelope
history and readable META keys, retained-route instance labels, and centred
toolbar zoom with a fit-relative percentage. The **33-test** browser suite
passes against the release binary, including console checks, keyboard paths,
desktop/narrow layout, history and replay. The original grouped-time B21–B22
positions are no longer authoritative: waiting is selected from the actual
Loop fold. This does not claim an independent review of the corrected build.

Publication assets were regenerated from the same real browser at 1352×760.
The current flagship stills are at transitions **0, 23 and 39**; the GIF has
**120** retained-prefix frames and **30.000 seconds**, verified with ffprobe.
They replace the earlier 0/18/29 presentation, not any causal golden. The
manifest records every displayed prefix. The three views were inspected
locally; the independent visual gate above stays open.

Both `0.1.0-alpha` crate archives build after extraction. Because core is not
published yet, hosted-package verification uses the extracted core archive
through a command-local Cargo patch, not a registry publication. A direct
offline workspace package attempt correctly refuses that unpublished
dependency. License files, readmes, starter source and embedded UI assets are
included. At that checkpoint Cargo warned about missing public repository/
documentation URLs; the 18 September metadata handoff above resolves their
choice, not their deployment.
`publish = false` remains in force; no release tag has been created.

macOS arm64 and x86-64 optimized binaries are built with
`hosted-ui,hosted-websocket`, excluding HTTP/3. Both create and simulate the
starter graph. The Intel binary also passes echo under Rosetta; that is not
a native Intel-host qualification. Archives and SHA-256 values are local
evidence, not announced downloads. Linux cannot be qualified on this host
without a target environment; the prepared manual build workflow has not
been run remotely. The [two external quickstart trials](quickstart-trials.md)
remain unperformed.

## Retry journal-scan debt before M2

The 18 September Fable prereview identifies repeated full-prefix traversal in
`runtime/vm/retry_manager.rs` (now `runtime/execution/retry_manager.rs`):
`synchronize_retry_closures` scans when Calls
are open, `next_dated_recurrence` scans for retained creation order when both manager
folds exist, and `step_retry_manager` scans when work is ready. `MemJournal`
also performs linear `find_call` / `find_envelope` lookups. This is a structural
cost analysis, not a measured latency claim: S eligible steps over a prefix
of up to J records can cost O(S × J), hence O(J²) when both grow together.

This remains a named M2 scalability debt, not a newly failed M1 gate. Before
durable storage, qualify derived indexes for exact Calls, envelopes and the
winning retained deadline creation order, including recovery reconstruction and
bounded-memory costs. Do not turn a retained-prefix traversal into disk I/O
on every step or replace the journal's tie-breaker with RAM/scheduler order.
No optimization, index format, journal fact or golden change is made in this
documentation follow-up.

## Embedded code-size watch before Saga

### 0.2.0-alpha language gates: baseline and gate 0, 26 November 2026

Both fixed Cortex-M33 workloads report `SPIKE_OK`. Each language gate adds
one row below, with deltas from its predecessor. Code is `.text + .rodata`;
heap is the allocator high-water mark, including complete recovery for Retry.
The limits remain 1 MiB of code and 128 KiB of heap. A gate crossing either
limit on either fixed workload does not merge.

| Gate | Echo code, B (delta) | Echo heap, B (delta) | Retry code, B (delta) | Retry heap, B (delta) |
|---|---:|---:|---:|---:|
| 0.1.1-alpha baseline, `c46506bd` | 974,148 | 111,684 | 1,047,052 | 129,268 |
| 0, shared stable ordering | 919,228 (-54,920) | 111,684 (0) | 990,972 (-56,080) | 129,268 (0) |
| 0 heap pass, opt-in observations and bounded preparation | 920,044 (+816) | 83,332 (-28,352) | 989,612 (-1,360) | 68,044 (-61,224) |
| 1, source spellings (26 November 2026) | 920,056 (+12) | 83,332 (0) | 989,632 (+20) | 68,044 (0) |
| 2, authored keyed lifetimes and birth-state checks | 920,056 (0) | 83,332 (0) | 989,632 (0) | 68,044 (0) |
| 3, owner key reads, scalar text, exact durations and UTC responses | 916,412 (-3,644) | 83,332 (0) | 985,876 (-3,756) | 68,044 (0) |
| 4, computed projections, proven reads, optional operations and string tests | 926,368 (+9,956) | 83,332 (0) | 995,864 (+9,988) | 68,044 (0) |
| 4 review, typed defaults and integer comparisons | 926,408 (+40) | 83,332 (0) | 995,912 (+48) | 68,044 (0) |
| 4 second review, numeric equality and closed struct projections | 927,176 (+768) | 83,332 (0) | 996,672 (+760) | 68,044 (0) |
| 4, exact-number equality and declared binding types | 927,784 (+608) | 83,332 (0) | 997,304 (+632) | 68,044 (0) |
| 4, exact-number leaves in composite comparisons | 931,268 (+3,484) | 83,332 (0) | 1,000,764 (+3,460) | 68,044 (0) |
| 4b, numeric conversions and typed wire reads | 971,992 (+40,724) | 85,020 (+1,688) | 1,041,528 (+40,764) | 69,700 (+1,656) |
| 4b review, numeric members at a declared destination | 972,024 (+32) | 85,020 (0) | 1,041,560 (+32) | 69,700 (0) |
| 4c, primitive types and lossless JSON reads | 973,960 (+1,936) | 85,020 (0) | 1,043,464 (+1,904) | 69,700 (0) |
| 4c review, bounded string literals in union branches and collections | 973,944 (-16) | 85,020 (0) | 1,043,448 (-16) | 69,700 (0) |
| 4c review, bounded literal map keys | 974,168 (+224) | 85,020 (0) | 1,043,680 (+232) | 69,700 (0) |
| 5, Process exit symbols and the lost-answer advisory | 974,168 (0) | 85,020 (0) | 1,043,680 (0) | 69,700 (0) |
| 3-pilote, HttpClient codec refusal messages | 974,444 (+276) | 85,020 (0) | 1,043,956 (+276) | 69,700 (0) |
| 1-interne, Rust string and lifetime names | 974,652 (+208) | 85,020 (0) | 1,044,164 (+208) | 69,700 (0) |
| 1-interne review, source notation in diagnostics | 974,416 (-236) | 85,020 (0) | 1,043,876 (-288) | 69,700 (0) |
| 1-interne second review, string helpers and refusal messages | 974,432 (+16) | 85,020 (0) | 1,043,892 (+16) | 69,700 (0) |
| 0.2.0-alpha final candidate (1 December 2026) | 974,424 (-8) | 85,020 (0) | 1,043,884 (-8) | 69,700 (0) |
| 8, JSON codec parity and port checks | 973,624 (-800) | 85,020 (0) | 1,043,028 (-856) | 69,700 (0) |
| 8 review, array and map-key membership | 974,552 (+928) | 85,020 (0) | 1,043,964 (+936) | 69,700 (0) |
| 0.2.1-alpha candidate (24 December 2026) | 975,744 (+1,192) | 85,020 (0) | 1,043,996 (+32) | 69,700 (0) |

For 0.2.1-alpha, both images returned `SPIKE_OK` under QEMU. Echo kept
its CI hash, 67 records and 72,832 B of code headroom. Retry recovered
17 records and has 4,580 B of code headroom, 484 B above the 4,096 B
reserve. Neither heap peak changed.

After the membership review, both images returned `SPIKE_OK`. Echo kept
its CI hash and 67 records; Retry recovered 17 records with 4,612 B of
code headroom, 516 B above the reserve. Neither heap peak changed.

Before the review, both images returned `SPIKE_OK`. Echo kept its CI hash and
74,952 B of code headroom. Retry kept 5,548 B, 1,452 B above the gate's
4,096 B reserve. Neither heap peak changed.

Before gate 8, the Echo image passed the CI semantic-hash check and retained 67
records. Retry retained 17 records through recovery. Both returned
`SPIKE_OK`. Echo has 74,152 B of code headroom and 46,052 B of heap
headroom; Retry has 4,692 B of code headroom and 61,372 B of heap
headroom under the same limits.

Both images returned `SPIKE_OK` in both reviews. After the second review,
Echo has 74,144 B of code headroom and Retry has 4,684 B. The package
hashes and peak heaps did not change.

Both images returned `SPIKE_OK` with unchanged package hashes at the
HttpClient change. Echo has 74,132 B of code headroom; Retry has 4,620 B.
The peak heaps are unchanged, including Retry recovery.

At gate 5 the regenerated Echo and three-attempt Retry packages both returned
`SPIKE_OK`. Under the 1 MiB code limit the margins are 74,408 B and 4,896 B,
respectively. Neither the new enum spelling nor the host-only advisory grew
the images. The [identity inventory](language-0.2-identity.md#process-exit-symbols-and-sensitivity-levels)
records the package hash changes separately from those measurements.

Gate 4c: Echo retained 67 records and Retry retained 17 after recovery.
Both returned `SPIKE_OK` with their gate 4b package hashes. Code headroom
is 74,616 B for Echo and 5,112 B for Retry. The local JSON binding fix
and the diagnostic wording change were weighed separately: neither changed
the code size or peak heap of either image.

After the bounded string literal correction, both workloads again returned
`SPIKE_OK` with the same record counts and heap peaks. Echo has 74,632 B
of code headroom; Retry has 5,128 B, above its 4,096 B review floor.

With bounded literal map keys, Echo retains 74,408 B of headroom and
Retry retains 4,896 B. Both returned `SPIKE_OK` with the same record
counts, hashes and peak heap as the preceding review.

Gate 4b: both fixed images report `SPIKE_OK`, with 67 Echo records and
17 Retry records. Compared with `04370fea`, package hashes are unchanged.
Echo has 76,584 B of code and 46,052 B of heap left. Retry has 7,048 B of
code and 61,372 B of heap left after recovery. The limits did not change.

After the declared-member correction, both workloads still report
`SPIKE_OK`, the same hashes, record counts and heap peaks. Retry has
**7,016 B of code headroom**. The additional 32 B are in `.text`;
`.rodata` is unchanged.

At the start of the primitive-type change, display, comparison and
conversion reuse the same shortest floating-point digits. Measured in
the same checkout as the gate 4b baseline: Echo uses 971,108 B of code
(916 B less), Retry 1,040,652 B (908 B less, **7,924 B headroom**).
Both return `SPIKE_OK`, with unchanged heap peaks of 85,020 and 69,700 B.
With the eleven numeric source widths, Echo uses 971,692 B of code and
Retry uses 1,041,212 B (7,364 B headroom). Both return `SPIKE_OK` with
the same respective heap peaks.
The display test compares 32,768 bit patterns at each of binary32 and
binary64 with Rust's display, plus signed zero, nonfinite and limit cases.

#### Where the Retry image grew

From the merged gate 4 (`04370fea`) to the reviewed gate 4b (`4ad84f7a`),
`.text` grew from 922,492 to 949,608 B and `.rodata` from 78,272 to
91,920 B. The 51,904 B of headroom measured earlier in gate 4 predated
two changes costing 632 and 3,460 B; the merged baseline had 47,812 B.

| Linked symbol owner | Text delta, B | Read-only data delta, B |
|---|---:|---:|
| Rust `core` (including primitive methods) | +13,594 | +10,416 |
| `rastok_core` | +10,750 | 0 |
| `alloc` | +1,492 | 0 |
| Compiler builtins and runtime ABI | +1,176 | 0 |
| Spike | +32 | 0 |
| `blake3`; two allocator crates | -4 | 0 |
| Anonymous symbols, padding and other unattributed bytes | +76 | +3,232 |
| **Total** | **+27,116** | **+13,648** |

The two release ELFs use LTO. These are disjoint linked address ranges
from `llvm-nm --print-size --demangle`, reconciled to `llvm-size -A`;
inlined instructions count with their enclosing symbol, not with the
source file they came from. The hosted compiler is not linked.

The largest single addition is the shared decimal-to-float table
`POWER_OF_FIVE_128` (10,416 B). Decimal-to-float routines and the
`f32`/`f64` string parsing entry points add 6,672 B of text. The
float-to-decimal routines add 3,642 B net, including 1,926 B for
`dragon::format_exact` and 1,088 B for `grisu::format_exact_opt`.
The existing shortest-format routines did not grow. Other large linked
symbols are `numeric::convert` (+2,244), `rescale_decimal` (+1,656),
`structural_values_equal` (+1,592) and `parse_declared_number` (+1,468).
These are symbol deltas, not independently recoverable savings:
`DataType::narrow`, for example, shrank by 1,712 B.

Two places to investigate before adding more code are the precision-based
binary16 formatter and the format-then-parse path used by conversions.
A shared shortest-digit representation could feed both display and
conversion without rebuilding a string just to parse it. Removing the
exact-format routines or the parsing table would only save space if the
last linked user disappeared. For exact-number comparison,
`rendered_double` also builds a `Value` and an `EvalValue` just to extract
a coefficient and scale. That extraction could share a direct result
with conversion; it does not require changing the stored number. Any
replacement must preserve halfway
cases at each width, subnormals, signed zero, nonfinite values and the
display rule. Parsing as `f64` and then casting to `f32` is not an
equivalent shortcut. No such change or saving is claimed here.

Gate 4: Echo retains 67 records and Retry retains 17 after recovery. Both
report `SPIKE_OK`. With composite equality, Echo leaves 117,308 B of code
and 47,740 B of heap; Retry leaves 47,812 B of code and 63,028 B of heap.
These fixed workloads measure the linked reader and evaluator, not the cost
of compiling source on the host.

Gate 3: both fixed Cortex-M33 workloads report `SPIKE_OK`, with the same
67 and 17 records. Echo leaves 132,164 B of code and 47,740 B of heap;
Retry leaves 62,700 B of code and 63,028 B of heap after recovery.

Gates 1 and 2: both fixed images report `SPIKE_OK` (67 Echo records and 17 Retry
records). Echo leaves 128,520 B of code and 47,740 B of heap; Retry leaves
58,944 B of code and 63,028 B of heap after complete recovery.

Gate 0 leaves **129,348 B of code / 19,388 B of heap** for Echo and
**57,604 B / 1,804 B** for Retry. The latter code margin covers the additions
weighed in isolation: 104 B for integer formatting, 1,440 B for the three
text functions and 13,168 B for float formatting (14,712 B in total). This
is not a measurement of the combined image. Optional forms and date,
duration and decimal formatting still need their own measurements.

The baseline was built on `main` before the change. Both sides used the
same checkout path and the fixed-workload commands below: rustc 1.97.1,
Thumb ARMv8-M, size optimization, LTO, one codegen unit, QEMU 11.1.3
with `-icount shift=0`. The packages are byte-identical. Echo retains
67 records and Retry 17. Echo decode took 27,134 / 27,154 ticks before /
after; Retry took 19,953 / 19,977. The 1,984 B vector table is excluded on
both sides; neither image uses stack instrumentation.

**Why the code shrank.** Before the change, distinct text symbols in
`core::slice::sort::stable` accounted for 61,920 B in Retry
(`llvm-nm -S --demangle`, aliases counted once by address and size).
Afterwards they account for 13,126 B. Large unordered tables sort a
single vector of original indices and permute the rows in place. The
original index breaks ties; each sort still uses its original comparison.
Scratch is one machine word per row, not a second table of rows. Sorted
tables and tables of at most 16 rows need no scratch. The 4,096-row test
took 51,634 comparisons; insertion sorting that same input took 4,199,568.

**Loading a large plan.** On the arm64 host, an App fanned its text input
out to 512 identity Operators and merged their outputs at its text output.
Operators (`op_0000` to `op_0511`) and routes were declared in reverse
order. Both compilers produced the same 58,480-byte package (1,024 edges).
The release binaries timed only `plan::decode` on these same bytes, with
three warm-ups then 21 samples per run. In three interleaved runs per
binary the medians ranged from 5.134 to 5.296 ms before, and from 5.161
to 5.230 ms after. These are local load times, not a throughput guarantee.

As a separate Cortex-M33 decode-only probe, the same layout with 16
Operators took 113,839 / 113,798 ticks, at the same 117,888 B heap peak.
With 20 Operators both revisions decoded the package but failed the spike's
heap check at **147,532 B**. The fixed-workload results are not a memory
bound for every valid plan.

### Gate 0 heap pass, 26 November 2026

Same packages, target, allocator, limits and fixed workloads as gate 0.
Echo retained 67 records and Retry retained 17; both reported `SPIKE_OK`.
With the peak counter reset after dropping live execution on a separate
instrumented run, Retry recovery alone peaked at **66,368 B** (previously
123,308 B). Live execution peaked at **68,044 B** (previously 129,268 B).
The uninstrumented gate includes both phases; Retry now has 63,028 B of
heap and 58,964 B of code in reserve.

An unobserved host no longer copies routed envelopes into port history.
That change alone lowered the Retry peak to 106,312 B. On this target
an observation is 160 B: the old 20,480 B allocation held 128 observations.
A prepared edge is 112 B; 33 singleton routes used to reserve four edges
each. Recovery now borrows the retained emission batch, and a rejected
Retry packet discards its candidate operation without copying the table.
A live commit still needs the emissions it will route after the journal
takes ownership of the record. A withheld batch has no routes to copy.
An operation (872 B) and a live instance (520 B) are allocated per actual
entry, not inline in every spare slot of an ordered-map leaf. In isolation
moving live instances out of the leaves saved 4,632 B on Retry.
The journal still owns the committed emissions and grows with its records.

**Package loading.** The same reverse-declared fan-out packages were read
before and after. These are decode-only heap peaks, not execution capacity:

| Operators | Gate 0 (B) | Heap pass (B) | Under 128 KiB after? |
|---:|---:|---:|:---|
| 4 | 32,616 | 19,200 | yes |
| 8 | 61,040 | 36,200 | yes |
| 16 | 117,888 | 70,200 | yes |
| 20 | 147,532 | 88,740 | yes |
| 32 | 231,608 | 138,224 | no, 7,152 B over |

The fixed Retry package still retains 5,708 B after opening; its loading
peak fell from 30,684 to 16,400 B. Array reservations share a budget of
input head bytes, so nested declarations cannot reserve against the same
bytes twice. The reader releases the decoded body tree before independent
plan validation and canonical re-encoding. The 32-operator package still
decodes and retains 67,036 B, or 71,188 B less than its peak. A streaming
reader could avoid holding a generic CBOR tree alongside the typed plan;
it was not implemented or measured here.

### Embedded code-size correction, 16 November 2026

The 0.1.1-alpha candidate exceeded the unchanged Retry/recovery code limit
before this correction: `.text` 976,904 B plus `.rodata` 85,356 B was
**1,062,260 B**, or **13,684 B above 1 MiB**. The same image completed its
workload and recovery within the heap limit. Runtime success did not close
the code-size gate.

The correction changes only construction of temporary sets in independent
plan validation. Graph Loop proof unions and transformed outcome sets use
insertion into an ordered set instead of collecting through a temporary
vector and sorting it. Join and multi-emission validation detect duplicate
ports by insertion, without copying and sorting the port list. The element
orders, deduplication, saturated counts, 1,024-outcome refusal and diagnostic
priority are unchanged. No execution, recovery, codec, package, Contract,
dependency, build-profile or workload change is included.

| Fixed workload | `.text` | `.rodata` | Code total | Margin below 1 MiB | Peak heap | Margin below 128 KiB |
|---|---:|---:|---:|---:|---:|---:|
| Echo, 32 admissions | 898,744 B | 74,428 B | 973,172 B | 75,404 B | 111,684 B | 19,388 B |
| Retry, complete recovery | 960,704 B | 85,356 B | 1,046,060 B | 2,516 B | 129,268 B | 1,804 B |

Both images report `SPIKE_OK`. Retry retains one operation, three Calls,
16 frames per channel, four bytes per frame, and 17 records. Its live heap
is 93,332 B and recovered heap is 93,196 B, with the same 129,268 B peak
before and after correction. Echo retains 67 records and the same heap
measurements as P6. Retry saves **16,200 B of code** against the freshly
rebuilt baseline. Neither limit was raised; the remaining Retry margins
still require remeasurement before core growth.

The package identities are unchanged:

- Echo: `a062a5a89b3514eda407523eca54910ec81bdcbc613d93f1f7be36f903ba90a1`.
- Retry: `8c00aa243cabc19a475d505cb2a5882a96055a03e89b5200a3f882cc9569ae54`.

Measurements use Rust 1.97.1, `thumbv8m.main-none-eabihf`, the unchanged spike
release profile (`opt-level = "z"`, LTO, one codegen unit), QEMU 11.1.3 and
LLVM 18.1.8 `llvm-size -A`. The code total is `.text + .rodata`, as in the
earlier qualification; the 1,984 B vector table is not included. Neither
stack nor layout instrumentation is enabled. Package decode takes 19,953
QEMU ticks for Retry versus 19,955 before; Echo takes 27,131 versus 27,136
in P6. Echo's relay measurement remains 1,958 ticks on average. These are
emulated measurements of the fixed workloads, not a hardware throughput
claim. Maximum Graph Loop proof memory and decoder stack were not requalified
by this code-size correction.

Reproduce from the repository root, with the checkout path recorded because
linked diagnostic paths can affect size:

```sh
qualification_dir=$(mktemp -d)
cargo run --offline --locked -p rastok --example retry_spike_package -- "$qualification_dir/retry.rkp" 3
(
  cd spikes/rp2350-emu
  env RASTOK_SPIKE_PACKAGE="$qualification_dir/retry.rkp" \
    RASTOK_RETRY_OPERATIONS=1 RASTOK_RETRY_FRAMES=16 RASTOK_RETRY_FRAME_BYTES=4 \
    RUSTFLAGS='-D warnings -C link-arg=-Tlink.x' \
    cargo build --offline --locked --release --features retry-qualification
  cp target/thumbv8m.main-none-eabihf/release/rastok-spike-rp2350 "$qualification_dir/retry.elf"
  env -u RASTOK_SPIKE_PACKAGE -u RASTOK_RETRY_OPERATIONS \
    -u RASTOK_RETRY_FRAMES -u RASTOK_RETRY_FRAME_BYTES \
    RUSTFLAGS='-D warnings -C link-arg=-Tlink.x' \
    cargo build --offline --locked --release
  cp target/thumbv8m.main-none-eabihf/release/rastok-spike-rp2350 "$qualification_dir/echo.elf"
)
for image in "$qualification_dir/retry.elf" "$qualification_dir/echo.elf"; do
  llvm-size -A "$image"
  qemu-system-arm -M mps2-an505 -cpu cortex-m33 -kernel "$image" \
    -nographic -monitor none -serial none \
    -semihosting-config enable=on,target=native -icount shift=0
done
```

Local build logs, ELF files, symbol inventories and QEMU output are retained
under `/tmp/rastok-retry-size-20261116.9fksti`. The normal Retry build used
the unchanged package retained from P6; the commands above regenerate that
workload with the existing package generator. No reference witness is updated.

Qualification of this correction:

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | Exit 0 |
| Clippy, workspace, all targets and features, `-D warnings` | Exit 0 |
| Workspace tests, all features, `--no-fail-fast` | 64 groups; 1,898 passed, 0 failed, 0 ignored |
| Workspace rustdoc, `--no-deps` | Exit 0 |
| Hosted build, `hosted-ui,hosted-websocket` | Exit 0 |
| `site_content` integration tests | 21 passed, 0 failed, 0 ignored |
| Core without default features | Exit 0 on `thumbv8m.main-none-eabihf`, `thumbv7m-none-eabi` and `riscv32imac-unknown-none-elf` |
| Reference witness checksums | All 39 unchanged: 31 traces, seven test goldens and the Echo spike package |
| Eight gallery trace comparisons | 29 scenarios passed |
| Seventeen published examples | Same diagnostics and semantic hashes as P7: 15 accepted, two refused |
| Regenerated Retry package | Byte-identical to the P6 package used above |

Cargo build, Clippy, tests, rustdoc and cross-target checks use
`--offline --locked`. The focused Graph Loop proof tests cover ordered set unions,
saturated counts and deduplication; the existing exact 1,024-outcome limit
test still passes. Adjacent and non-adjacent duplicate ports retain their
join and multi-emission refusals.

**Dated measurement — 7 October:** both fixed Cortex-M33 workloads pass.
Echo uses **112,656 B peak heap / 973,028 B code**, leaving **18,416 B /
75,548 B** under 128 KiB / 1 MiB. Retry with full recovery uses **130,560 B /
1,041,440 B**, leaving **512 B / 7,136 B**. The
[human-review inventory](human-review-v20-identity.md) records the executed
commands. No core growth is accepted without reclaiming bytes first. These
are workload measurements, not bounds for all admitted programs.

**Dated measurement — 18 September (v19):** the unchanged Retry/full-recovery
package passes QEMU with 17 records and **1,041,724 B code / 130,560 B heap**.
That leaves **6,852 B / 512 B** under the existing 1 MiB / 128 KiB gates.
The freshly blessed echo image passes with 67 records, **973,524 B code** and
**112,656 B heap**. These are workload-specific limits; maximum-size metadata,
JSON or retained-batch workloads are not thereby qualified. Further core
changes must remeasure before growth. The [C4 ledger](retry-c4-qualification.md)
records commands/evidence. Measurements below are historical checkpoints.

The 16 September **unblessed v19/v3 candidate** has its own
[Retry/full-recovery qualification](retry-c3-implementation.md#42-shared-admission-and-bounded-collection-construction-16-september).
Shared admission code and direct collection construction bring that image
from 1,104,268 B to **1,040,824 B**, leaving **7,752 B** below 1 MiB. Its
three-attempt, 16-frame-per-channel workload still peaks at **130,560 B**,
only **512 B** below 128 KiB. Reference echo measures **972,656 B** of code
and **112,656 B** peak heap. Both QEMU workloads pass their unchanged gates;
this is not a blessing of the candidate format or an embedded bound for
unmeasured annotation growth, JSON bodies or storage-refusal batches.

The subsequent [declared-annotation checkpoint](annotation-types-m1.md#11-declared-descriptive-applications-16-september)
remeasures that same Retry package at **1,046,444 B** of code and unchanged
**130,560 B** peak heap (`SPIKE_OK`, 17 records). Only **2,132 B** of code
margin remain. This checks the new decoder/validator on the fixed workload,
not the additional retention of large metadata tables or future business
measure bindings. Those workloads still require measurement before closure.

The [additive business binding](annotation-types-m1.md#13-additive-business-binding--implementation-inventory-16-september)
subsequently measures **1,048,232 B** (`.text` 964,612 + `.rodata` 83,620),
with **344 B** of code margin and unchanged **130,560 B** heap peak. QEMU
retains the same 17 records and reports `SPIKE_OK`. The initial implementation
exceeded 1 MiB; shared definition-check storage, allocation-free standard-schema
comparison and in-place canonical annotation sorting remove that excess.
The fixed unannotated Retry image exercises validation/recovery, not a
maximum-size annotation table or an embedded accounting query. Those profiles
remain unqualified; neither gate was raised and no golden was changed.

The [named monetary profile](annotation-types-m1.md#14-named-monetary-quantities-16-september)
then measures **1,048,344 B** (`.text` 964,620 + `.rodata` 83,724), **232 B**
below the same code gate, with unchanged **130,560 B** peak heap. The
definition-table walk was simplified first (576 B saved in isolation);
read-only schema validation no longer clones the type and annotation table.
The fixed Retry/recovery image again reports 17 records and `SPIKE_OK`.
This is not evidence for linked embedded accounting queries or maximum-size
metadata tables: those qualification gates remain open. No bound was raised.

The [17 September timer-order correction](retry-c3-implementation.md#8-mixed-timers-bounded-publication-and-exact-instances--17-september)
remeasures the unchanged Retry/full-recovery workload at **1,048,368 B**
(`.text` 964,644 + `.rodata` 83,724): +24 B, leaving **208 B** below 1 MiB.
Peak heap remains **130,560 B**, with **512 B** of margin. The same candidate
package hash, 17 records and `SPIKE_OK` are retained. Reference echo is
**980,172 B** of code and **112,656 B** peak heap, 67 records and `SPIKE_OK`.
These measured margins require remeasurement before further core growth;
neither workload establishes a bound for maximum-size annotated payloads.

The [projected JSON profile](openai-responses-hydration.md#implementation-and-qualification--17-september)
remeasures that exact Retry package at `.text` **964,764 B** + `.rodata`
**83,756 B** = **1,048,520 B**, **56 B** below 1 MiB. Peak heap remains
**130,560 B**, 512 B below 128 KiB; the same hash, 17 records and `SPIKE_OK`
are retained. The source/core attribute mirrors agree. This image includes
the independent schema/profile validation, not a hosted JSON response or a
maximum annotation-inspection workload. Further core growth requires a
measured reduction first or a separately approved bound change; neither
threshold has been raised. Evidence: `/tmp/rastok-json-profile.ygk4aj/`.

The [explicit-unit registry retirement](annotation-types-m1.md#16-explicit-unit-migration-inventory--17-september-before-implementation)
then removes the implicit-name lookup and its obsolete carrier/subset types.
The **same** 956-byte Retry/full-recovery package measures `.text`
**963,420 B** + `.rodata` **83,136 B** = **1,046,556 B**: 1,964 B recovered,
**2,020 B** below 1 MiB. Peak heap remains **130,560 B**, **512 B** below
128 KiB. The package hash, three Calls, 16 frames per channel, 17 records
and `SPIKE_OK` are unchanged. This is still the fixed Retry workload, not
maximum annotation storage or linked individual inspection. No gate was
raised. Evidence: `/tmp/rastok-measure-migration.tZmKT9/spike-fixed.log`
and `spike-size.log`.

The 14 September resident Process pass retains **111,732 B** peak heap on
the same Cortex-M33 echo workload, leaving **19,340 B** below 128 KiB.
`.text` **881,788 B** + `.rodata` **69,680 B** = **951,468 B**, leaving
**97,108 B** below 1 MiB. That is **408 B** above the two-budget shutdown
checkpoint, with unchanged heap. QEMU reports `SPIKE_OK`, 67 records and the
same echo hash. The Unix Driver is hosted-only; these measurements qualify
the core changes, not 64 resident children or arbitrary deployment workloads.

The gateway ownership correction was remeasured on 14 September: the same
**111,732 B** heap and **951,468 B** text/rodata, 67 records and echo hash.
All three bare-metal compilation targets pass as well; no gate was raised.

The `has` and resumable-time follow-up was remeasured on the same workload:
**111,732 B** peak heap (unchanged), `.text` **882,204 B** plus `.rodata`
**69,824 B** = **952,028 B**. Code grows **560 B**, leaving **96,548 B** below
1 MiB; heap still has **19,340 B** below 128 KiB. `SPIKE_OK`, 67 records and
the echo hash remain unchanged. The three no_std targets pass. No memory or
code-size gate was increased.

The [R9 Cortex-M33 measurement](spike-rp2350-emulated.md) retains **927,060 B**
of `.text` plus `.rodata` against the unchanged **1,048,576 B (1 MiB)** gate:
**121,516 B (118.7 KiB, 11.59%)** remain. This is the existing non-Loop relay's
linked image, not peak-memory qualification of a Graph Loop or recovery workload.
Before Saga or another core expansion, remeasure code size and heap first,
record the delta against R9 and identify the growing sections. A gate increase
requires an explicit decision; a green heap measurement does not substitute
for the code-size gate.

The [v17 host-terminal amendment](loop-host-terminal-v17.md) was remeasured on
2026-09-08 with the same echo workload: `.text` **860,700 B** plus `.rodata`
**68,156 B** = **928,856 B**, a **1,796 B** increase from R9. The unchanged
1 MiB code gate retains **119,720 B**; peak heap remains **111,452 B**, with
**19,620 B** below 128 KiB. `SPIKE_OK` retains 67 journal records. These remain
workload-specific measurements, not worst-case Loop or recovery bounds.

The 2026-09-09 bounded-join correction and diagnostic-reader seams retain
**111,452 B** peak heap on that same Cortex-M33 workload. The rebuilt image is
`.text` **860,404 B** + `.rodata` **68,172 B** = **928,576 B**: **280 B less**
than the v17 measurement, with **120,000 B** below the code gate. QEMU reports
`SPIKE_OK`, the same echo hash and 67 retained records; the worst relay sample
is 2,065 calibration ticks. This does not qualify the hosted recording codec
for bare metal: file I/O and the debugger remain outside `rastok-core`.

The 2026-09-10 exact-instance closure amendment (v18) measures **111,732 B**
peak heap on the same relay: +280 B, leaving **19,340 B** below 128 KiB.
`.text` **881,156 B** + `.rodata` **69,624 B** = **950,780 B**: +22,204 B,
leaving **97,796 B** below 1 MiB. QEMU reports `SPIKE_OK`, 67 records and
the unchanged echo hash; the slowest relay is 2,093 calibration ticks.
No gate is raised. This prices the linked implementation and the unchanged
relay, not an embedded workload executing/recovering closure commands.
