# Language 0.2: semantic identity inventory

## 26 November 2026: source spellings

The baseline is the integration tree before the language rename, `a8728f1b`.
Check each baseline program with its own compiler and each migrated source
with the new compiler. The scalar type tag (7) and the literal bytes do not
contain a type or reader name. The effective network codec is different:
it is a word in the canonical attributes, even when the bytes on the wire
are identical. The four network Contract ids stay at `@1`.

| Published source under `examples/` | Before and after: semantic hash or refusal |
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

The following measured changes are due solely to the effective codec word.
The other three network representatives (bytes, bytes, JSON) do not move.

| Witness | Before | After |
|---|---|---|
| WebSocketClient representative in `contracts.rs` | `5370904835c93ee2d416df0d60f0e185e761ef56c8e275e152e5234fce1df515` | `5f747bb6099a4da2059e5dc5920c6d4b69d3013235e2c9c1fe7f22813f6f1af6` |
| `tests/fixtures/lab-http-source.rkg` (HttpServer) | `200e3637af663c30a9bf3ed230844cee9ded18a4663d6248fbbd625919aa136c` | `e0edaa8cbfc0388811fe695d33b4cefb7d9f0834b481677f3a3fe31818dd8836` |
| HttpClient with a verbatim banner containing `received` and a space on either side | `56275f585c4ed9b98096d81b4f49fa22f6188dfbd9ccae09a4d9441d27f52cee` | `2d1d322e5c84a94a0e8b40141a56362e59c7b1a7708629a65fd689d83d589245` |

Neither the plan package (1) nor the diagnostic recording (1) adds a field
or changes a tag. No reference package or causal trace is re-blessed.
