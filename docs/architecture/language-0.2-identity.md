# Language 0.2: semantic identity inventory

## 26 November 2026: source spellings

The baseline is the integration tree before the language rename, `a8728f1b`.
Check each baseline program with its own compiler and each migrated source
with the new compiler. The scalar type tag (7) and the literal bytes do not
contain a type or reader name. The effective network codec is different:
it is a word in the canonical attributes, even when the bytes on the wire
are identical. The four network Contract ids stay at `@1`.

| Published source under `examples/` unless noted | Before and after: semantic hash or refusal |
|---|---|
| `agent-chat.rkg` | `b6871786eb9c0e1c52f0ab12816c34a357b04761b9f85dd229d015947ee65caf` |
| `agent-dialogue.rkg` | `29ccff29c4e517630244c2c2ce2ea01ce52e07a2dc2ecfd48a1c023f534bfff7` |
| `agent-gateway.rkg` | `ac6c4c2d255b18e2190c317d4714b1594ce3305770f86dc1d982c53699dc88de` |
| `agent-http.rkg` | `09af51bcfa63123b15fecff35ddc2c1c44a2931e05e23fdf2fa734239f18963e` |
| `countdown.rkg` | `5c50af9b240a4af94e8a27501f54e493943281f91dff4a167f2a5e208a6b9406` |
| `csv-count.rkg` | `b021342e17286a4304d07d22795f5ab9f7654fc885fe8b57ad22e90d8c5821ef` |
| `echo.rkg` | `a062a5a89b3514eda407523eca54910ec81bdcbc613d93f1f7be36f903ba90a1` |
| `file-pipeline.rkg` | `850c57014dd9a7240ea670306bbdef0040e96ff2d78bfebfde32938a9ef9d44d` |
| `gauge.rkg` | `0d3ad43d9fb09c8626146342f6a50d1f4c387a8de52a47a3134a408cf74cb22e` |
| `jsonl.rkg` | `21d029fd305c7c7612d078ef59fd22a9038a5d1c2ee04826ba0f22ba4822e33d` |
| `keyed-retry.rkg` | `a6e528bbc1a7f1ecd9cfed6773a2bba1fc6f8342350821f799b623f140309510` |
| `sensor-alarm.rkg` | `2b7994353b59abd40ccbb012e61b97011d377c86555e575fdc7c18c8c20caf04` |
| `webhook-to-partner.rkg` | `9a9eac02bc87dbaccce163954edee0b2d2788c76749ed710258e25a52ab48a88` |
| `docs/examples/codex-websocket-gateway.rkg` | `ba7ca75e7c0e7d70225e5be125a574ee05a969090630e0d2c3a4693efd6c141e` |
| `docs/examples/dsl-showcase-complex.rkg` | Refused: `E-CONNECTOR-UNAVAILABLE` (Postgres) |
| `docs/examples/expense-approval.rkg` | `ee970253d5ab95691c6165a56fd03e0fb480357147ca81afd2ea87cc1f798c94` |
| `docs/examples/teams-codex-gateway.rkg` | Refused: `E-CHECK-DEFERRED` (top-level graph outside the App) |

The type-only program keeps `af777f37a5b2e37c93bcbe68bf9e2f97afe86bb012f14612b99338e0c767d953`.
The lifetime program keeps `74a24f9a72863deb60b009b164e177eb5cf77dd8e59d495f3c3db0eb290ab5fb`:
each kind still encodes as the same integer and its bound as nanoseconds.

The following measured changes are due solely to the effective codec word.
The other three network representatives (bytes, bytes, JSON) do not move.

| Witness | Before | After |
|---|---|---|
| HttpClient, one-codec conformance case | `d92d05afafb4a17ab1eb3097d374ffe61c337dce68f33220bf979d53c4d30c81` | `e678d7f17b324debf1cabea20b8e121cb412d8c637212118444ba52e84e8c27b` |
| HttpServer, one-codec conformance case | `ded542feaaba1a39741af6b3c8faea4977b0f2606c871dd1b1b4aa6238c40f19` | `790102756e665a2846b5ebadf9a2e1eb76df164b88fbf7e0f12fbbe227c88c7f` |
| WebSocketClient, one-codec conformance case | `5cb066ab21d6f2ab6c944007b7b69926aeceabeea43e716fed959b79d6233522` | `4fc616e864c9ff98e11493adbc0bcc4482f712aaadc140ca25deb0a37a846bba` |
| WebSocketServer, one-codec conformance case | `2a21ca0cb7a965cde50e6268c2120e257da0efd11a9baaded58f8828e83c9fd1` | `2a7efa1419d52d6af8086ce8810c8d63655964281fbc0eb25cd408d3a7e30841` |
| WebSocketClient representative in `contracts.rs` | `5370904835c93ee2d416df0d60f0e185e761ef56c8e275e152e5234fce1df515` | `5f747bb6099a4da2059e5dc5920c6d4b69d3013235e2c9c1fe7f22813f6f1af6` |
| `tests/fixtures/lab-http-source.rkg` (HttpServer) | `200e3637af663c30a9bf3ed230844cee9ded18a4663d6248fbbd625919aa136c` | `e0edaa8cbfc0388811fe695d33b4cefb7d9f0834b481677f3a3fe31818dd8836` |
| HttpClient with a verbatim banner containing `received` and a space on either side | `56275f585c4ed9b98096d81b4f49fa22f6188dfbd9ccae09a4d9441d27f52cee` | `2d1d322e5c84a94a0e8b40141a56362e59c7b1a7708629a65fd689d83d589245` |

Neither the plan package (1) nor the diagnostic recording (1) adds a field
or changes a tag. No reference package or causal trace is re-blessed.
