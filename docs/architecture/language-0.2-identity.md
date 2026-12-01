# Language 0.2: semantic identity inventory

## Release checkpoint: 0.1.1 to 0.2.0-alpha

Each compiler checked its own revision of the published examples. Of 17
sources, 15 produce plans in both versions. Eleven of those plans change
identity; four keep their identity. The two sketches produce no plan in
either version; their diagnostic codes are unchanged. The sections below
give the intermediate hashes and the reason for each change.

| Published program | 0.1.1-alpha | 0.2.0-alpha | Reason |
| --- | --- | --- | --- |
| `docs/examples/codex-websocket-gateway.rkg` | `ba7ca75e7c0e7d70225e5be125a574ee05a969090630e0d2c3a4693efd6c141e` | `83587b0126b75266ee560e1c2f1d66e852c474e4cdb59b2a2f6ffbc2054e03d6` | Process exit symbols. |
| `docs/examples/dsl-showcase-complex.rkg` | No plan | No plan | Sketch, not an executable example. |
| `docs/examples/expense-approval.rkg` | `ee970253d5ab95691c6165a56fd03e0fb480357147ca81afd2ea87cc1f798c94` | `3752df3ce24bfabe003ccacbe7705287108a8666a56c13303677c9b66f8bff23` | Both approval branches stop the instance; the HTTP exit carries a message. |
| `docs/examples/teams-codex-gateway.rkg` | No plan | No plan | Sketch, not an executable example. |
| `examples/agent-chat.rkg` | `b6871786eb9c0e1c52f0ab12816c34a357b04761b9f85dd229d015947ee65caf` | `aa16fe5ffdef10295357a693ed33001cf3c671539c3d8fe3651aef481f7b9d42` | Optional JSON reads, bounded Content-Type and Process exit symbols. |
| `examples/agent-dialogue.rkg` | `29ccff29c4e517630244c2c2ce2ea01ce52e07a2dc2ecfd48a1c023f534bfff7` | `8381f08f18ed5054e37e3aab45c3274b23a41c3fb554a7f994fcb8bb3a13ba9a` | Process exit symbols; one wire message, a string input alternative and a checked JSON reply. |
| `examples/agent-gateway.rkg` | `ac6c4c2d255b18e2190c317d4714b1594ce3305770f86dc1d982c53699dc88de` | `09b7386ab91cea048faf6c0cf63cfe38a07c984f2572d85800e25c600eeb03ae` | Process exit symbols. |
| `examples/agent-http.rkg` | `09af51bcfa63123b15fecff35ddc2c1c44a2931e05e23fdf2fa734239f18963e` | `52b765ba79b1ea25c92d5d716d0d2f3e91bcd159dd81809e858b354dcd122d2d` | Two-hour idle sessions, named exit routes and the HTTP exit message. |
| `examples/countdown.rkg` | `5c50af9b240a4af94e8a27501f54e493943281f91dff4a167f2a5e208a6b9406` | Same hash | Unchanged plan. |
| `examples/csv-count.rkg` | `b021342e17286a4304d07d22795f5ab9f7654fc885fe8b57ad22e90d8c5821ef` | `1c05075a1714065a23b59efddcffc9e26ecf3618ddee3760216b2944f32277ed` | Process exit symbols. |
| `examples/echo.rkg` | `a062a5a89b3514eda407523eca54910ec81bdcbc613d93f1f7be36f903ba90a1` | `9ba2a599be4fa4586f4e5caa737849b3e343a968d38a7eb99e3aa57475e105cf` | Process exit symbols. |
| `examples/file-pipeline.rkg` | `850c57014dd9a7240ea670306bbdef0040e96ff2d78bfebfde32938a9ef9d44d` | Same hash | The byte type keeps its compact encoding; spelling out the exit routes preserves the plan. |
| `examples/gauge.rkg` | `0d3ad43d9fb09c8626146342f6a50d1f4c387a8de52a47a3134a408cf74cb22e` | Same hash | Unchanged plan. |
| `examples/jsonl.rkg` | `21d029fd305c7c7612d078ef59fd22a9038a5d1c2ee04826ba0f22ba4822e33d` | `8a3319716d854843bb67ad2c3cea45747767ff808eb924f3c8f0b603cf5d64f1` | Optional JSON member reads and Process exit symbols. |
| `examples/keyed-retry.rkg` | `a6e528bbc1a7f1ecd9cfed6773a2bba1fc6f8342350821f799b623f140309510` | `98f50438c7e3285ad952d34f94123cf760a8e4f60f14f6ef9446ad9ccc373b1d` | Process exit symbols. Listing the remaining exit routes preserves their meaning; checked JSON reply. |
| `examples/sensor-alarm.rkg` | `2b7994353b59abd40ccbb012e61b97011d377c86555e575fdc7c18c8c20caf04` | Same hash | Explicit persistent lifetimes preserve the old plan. The warnings do not enter it. |
| `examples/webhook-to-partner.rkg` | `9a9eac02bc87dbaccce163954edee0b2d2788c76749ed710258e25a52ab48a88` | `4583fb2221dac2d4c535ef23eb79b2682fb02d8aafe91e8ace4e365738c854aa` | Five-minute idle delivery instances with closing budgets, named exit routes and the HTTP exit message. |

Regenerating the 31 checked-in reference traces from the candidate reproduces
all 605 journal records and all 31 seals, byte for byte. Compared with the
0.1.1 release, 20 whole traces are unchanged. The other eleven are two HTTP
response traces (the new exit message), two dialogue traces (the input union
and JSON wire), two keyed Retry traces (JSON replies and parent identity),
and five webhook traces (idle lifecycle and Retry parent identity).

Changing the crate version at gate 7 did not change a plan or a record.
At that gate all 174 tracked sources and 79 language witnesses had the
same results as at `445a71d2`; all 223 generated traces matched.
The two source-spelling witnesses retain the hashes
listed under [Source spellings](#26-november-2026-source-spellings).

## HttpClient codec refusal messages

The baseline is `dfd6b933`. The closed `HttpClientExit` union now includes
a string field in `DecodeFailed`. A plan that contains the exit type
therefore changes identity even if it only drains the port or never
receives that outcome. The Contract stays `std/http-client@1`; package
format 2 and recording format 1 do not change. No package golden changes.

Across 174 tracked programs, these 14 hashes changed, with the same check
verdicts and diagnostic codes. The last six rows list the affected language
witnesses among 79 checked. The original R-014-c mock explicitly constructs
an empty case and now refuses with `E-PORT-TYPE`; adding the required
message on a copy gives the hash shown and both scenarios pass.

| Program | Before | After |
| --- | --- | --- |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-139-secret-and-fake.rkg` | `3e90b6943d84745f3f203570e5ffd3caeb47f5bbb6f8cd560e144f4560fcd649` | `627762cdd70d91d9b1a8d6935b57204168c6d2c5106d8f793927bad2bac04bd9` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-164-advance-and-fake.rkg` | `b2e0ffd9ad2f2c4f935b992ae153d09ca9230dcc8219db31ac374df31553efbc` | `081bd3ccb6bf06f8c0bf107e11fc10c2f85165d269d1285d134646c4a4e7c063` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-169-join-bounded-no-key.rkg` | `747ed38b0af5c96c8ed1ec8fdac139b81d59c921ff02e25fdcd835d4989ec27d` | `914e45e8104bfa42e3d39d17e9b6b25adbe2e12a97be3f5485e60872248c59e0` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-169-join-http.rkg` | `534341c7589b19cda4f2be5824cb96fdfb6457197fce8fb3e629acb00a361e63` | `30703fce52a95b0230848c181fe5ec0144e6799810b26a9ffe4d691c6ca3c9de` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-169-join-keyed-and-bounded.rkg` | `794575448e6cf2db15935ccad9a1ae907fd1386bdd5a876735cbf98913eb8493` | `bf9d8b90ad7dbe97cf678ba6e4637bb6093e38906a13b8bbec611bf90c8169fc` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-176-date-through-a-variant.rkg` | `e6d75915e38f0a9bd86abe6fa64b0a0368cf9161c33abe769e308d61e341ef65` | `3e2b219513522ae34c80d655e1fce1ab9ae43123e1f064d0a082067ee175cb92` |
| `crates/rastok/tests/fixtures/language_0_2/lost-answer-catchall.rkg` | `262e4ed3ec5a09826e1309e7857cb72ddd35cc13bd16d225afc6376f9df54538` | `819e1e6cdc3a63a2d70c5db13ed8986819da97acbbfdbe1dd725124fc3953d97` |
| `crates/rastok/tests/fixtures/language_0_2/lost-answer-named.rkg` | `574c29744dc2a3109c3e4ced0f1c20675202257c96690c2aa1256e47020787ee` | `bae85c85b5a1462b03aa6b6c4bc4bfe5ac57356aa151865a503d3061980e52ee` |
| `crates/rastok/tests/fixtures/language_0_2/lost-answer-readback.rkg` | `bd445a63110dd5eec1c626670f678eb454e9f388294d0a33896ff1cf58b930be` | `7ea1fa489a0aec878721d0a47417935d9fb31a0fcddd69fbed9e88066f10b4b8` |
| `crates/rastok/tests/fixtures/language_0_2/lost-answer-retry.rkg` | `d7ed5f3ce854bdaefd19a316a90164a9edfe2635afbddff7d181a145fb537a2c` | `e14154fe487049dbdcf893c82b5976017b968919fbfdaf72b01caba9429b06fe` |
| `crates/rastok/tests/fixtures/ui-retry.rkg` | `745d90987c791796fdd3bf622d674601c5ae8a0ff62e87da813e752cc00cc26b` | `92e6fcb11538da82e3289010f90b990f7177724ba9cad6f0fee5cf1cdce0d67e` |
| `docs/examples/expense-approval.rkg` | `e5b0731d4d14d3b45e65357b4d2b290d24003fbca930912e9279369cc3919cb1` | `3752df3ce24bfabe003ccacbe7705287108a8666a56c13303677c9b66f8bff23` |
| `examples/agent-http.rkg` | `bd9ff1b913ef94b574459c6b8935bc8a141cbb6b951015107d7ca3e4c23525d5` | `52b765ba79b1ea25c92d5d716d0d2f3e91bcd159dd81809e858b354dcd122d2d` |
| `examples/webhook-to-partner.rkg` | `1b6f18931cccf4b28c0ead16785f6972a1376c10b63789c86661994e3337382a` | `4583fb2221dac2d4c535ef23eb79b2682fb02d8aafe91e8ace4e365738c854aa` |
| `R-014-c` | `10a04c20213bdb34eb6b7bc9f1f5038cd238bb39020e2556c618ecd832e1790c` | `312f43c65d3594e4279ba43bf2dca67aeb1dcddaa851d3f3e6a1e8c9639c1850` (migrated mock) |
| `R-142-a` | `bd445a63110dd5eec1c626670f678eb454e9f388294d0a33896ff1cf58b930be` | `7ea1fa489a0aec878721d0a47417935d9fb31a0fcddd69fbed9e88066f10b4b8` |
| `R-142-d` | `d7ed5f3ce854bdaefd19a316a90164a9edfe2635afbddff7d181a145fb537a2c` | `e14154fe487049dbdcf893c82b5976017b968919fbfdaf72b01caba9429b06fe` |
| `R-142-e` | `574c29744dc2a3109c3e4ced0f1c20675202257c96690c2aa1256e47020787ee` | `bae85c85b5a1462b03aa6b6c4bc4bfe5ac57356aa151865a503d3061980e52ee` |
| `R-142-g` | `262e4ed3ec5a09826e1309e7857cb72ddd35cc13bd16d225afc6376f9df54538` | `819e1e6cdc3a63a2d70c5db13ed8986819da97acbbfdbe1dd725124fc3953d97` |
| `R-178-e` | `2d1d322e5c84a94a0e8b40141a56362e59c7b1a7708629a65fd689d83d589245` | `9087a88ab6d88069f696a8c08ffe362b0d1a47afc3dbe1130148988ad59ce387` |

Two inline Contract test programs also pin a plan containing that exit:

| HttpClient representative in `tests/contracts.rs` | Before | After |
| --- | --- | --- |
| TLS and headers, bytes codec | `434e357af935e68e8ca147e89d3e4d510af6fee33342a24ca7b927fe02a125b6` | `50b19e1c84b4bd0e43e0ae6af0ef55492a4ee92624a5ddb61c5a4a1403152ddf` |
| Implicit and explicit defaults, JSON codec | `a4fb15776c076e3d276f8cac3d04a604d9d0a5a5f725c199b8d11cd45d8642a5` | `1df1c468c876c25f39d5614349d667ff0b9d494013d8755913551ac368640b76` |

The eight gallery comparisons exercise 29 scenarios. Seven reference
traces change. The table gives zero-based journal record indexes and the
BLAKE3 seals. In the two `responses.*` traces the affected records carry
the new message. In the five `webhook.*` traces only the Retry parent's
plan hash changes. No record was inserted, removed or reordered, and no
timestamp, envelope id or other field changed. The seals follow the records.

| Reference trace | Changed records | Seal before | Seal after |
| --- | --- | --- | --- |
| `responses.http_errors.rkc` | 15, 16, 17 | `7b3107f2fe33c4ad15f6e42c7c7912e49ca6839c82a98acd325d732559dfaa33` | `fb88e5b900321d1a4dc7d66171255a0fefb04deb3ea1bccea0f2b5292b297fed` |
| `responses.schema_failure.rkc` | 6, 7, 9 | `451fa758b3a2e61ca4566d5be0ead739b4986648d679a602d0130d54680efb9a` | `42fcaa8ba4cbb40d943e3659c9020c8fcbfe61a640dc9ab718bae2ca70ee3761` |
| `webhook.duplicate.rkc` | 12, 38 | `c3300ec657c0478d5ca744274d7dceb7e526884ec5b04bd4b65eed47a7a83715` | `bf86f3c3b56a147ecb8eb7c50fbefa68f7861a9deab1bdbf1c2087ae0f9593a7` |
| `webhook.http_500.rkc` | 12 | `59179bd1cc1eef9ea65082168120954103cde4252ccb1fd8c9ea3ec085911c50` | `e260e8837f6f33a07c8c3fbd948392dceec86ac2bf5e3b5574f75dfda5e98bd2` |
| `webhook.nominal.rkc` | 12 | `a15d4e4dc320d0cbe87583bd2e4cb64132605d5516c5ed6ca5f64bb3a1542e7c` | `15ab14a07ba6e7bd0b44195b6da8f7c9aae3b23d44b36e9f508e3936aae7db48` |
| `webhook.partner_dead.rkc` | 12 | `f1c2fab4a18ff5017ad7523fc59ad7b47390f083daeb6efae1ddba09aecd2d6c` | `9ebc89eb9e8d294b461cffa7b47ce00efdc7615ad8b5e9ae69891e561a673b56` |
| `webhook.timeout_then_success.rkc` | 12 | `e0a0511fc6480e3b65a56b3611f4c950fb9a505bb657dca2346f7c0e616dc33a` | `b6eadd14b9d7bfe74a531d5fa23c5f0a937fcf952b3276b15a662f3d1e18ff5d` |

For completeness, the following generated traces also change. The R-176
and R-014-c traces now carry a message; the others carry the new plan hash
in a Retry parent. R-142-d exercises the same two scenarios as the tracked
retry fixture. Including the two scenarios of the migrated R-014-c witness,
211 of 225 generated trace pairs are byte-identical.

| Program | Scenario trace | Seal before | Seal after |
| --- | --- | --- | --- |
| `R-176-date-through-a-variant.rkg` | `r176.a_date_in_a_json_body.rkc` | `b9f3c3de8a6ce99c7d7a64c8ca7897d21138622e9b0da926f15b238fd78fb834` | `3a2cc819ced129a6346aae759ec0846d5999d88ef8f241fa2c434e6ce8d9ea67` |
| `lost-answer-retry.rkg` | `key_and_retry.a_lost_answer_is_asked_again_with_the_same_key.rkc` | `b7fb4a7953b34ce6643d7b0355b11f136c21f9f8aea2f47eb7a9d27610bcad4a` | `29926cbe10144eba299e64597b2ac88f8cd05df3ea3f2dc2b5ddc9b01c1532a9` |
| `lost-answer-retry.rkg` | `key_and_retry.a_partner_that_never_answers_ends_failed_after_three_attempts.rkc` | `1743dacfb71c55f1479421dcfa387fda19efd0257a791c3ab74a4c0a00dca3ea` | `6b9663c360dd503ce187f1d8df84cb3a6da0b6008ceb0050ede59e03a4feda76` |
| `ui-retry.rkg` | `retained.second_attempt.rkc` | `7e6df8d249eb8daf7d1773eb72ad317d3e3bf75a75183a1d35445246d1ad930c` | `bbe502580bb682f4399d9e343b1b96aa5e5ebf9f9959b09434b3515fd460b601` |
| `R-142-d` | `key_and_retry.a_lost_answer_is_asked_again_with_the_same_key.rkc` | `b7fb4a7953b34ce6643d7b0355b11f136c21f9f8aea2f47eb7a9d27610bcad4a` | `29926cbe10144eba299e64597b2ac88f8cd05df3ea3f2dc2b5ddc9b01c1532a9` |
| `R-142-d` | `key_and_retry.a_partner_that_never_answers_ends_failed_after_three_attempts.rkc` | `1743dacfb71c55f1479421dcfa387fda19efd0257a791c3ab74a4c0a00dca3ea` | `6b9663c360dd503ce187f1d8df84cb3a6da0b6008ceb0050ede59e03a4feda76` |
| `R-014-c (migrated mock)` | `L.a_malformed_date_ends_the_call_as_decode_failed.rkc` | `7bbc15fb64add45795aa158e0faad94002c724ac71592a17333688408757790c` | `baf004f7fbe9f8b913b85a9a4598e74bb3cb79324d5e2829ea2c7c0deb47aea6` |

## Process exit symbols and sensitivity levels

The overflow reason in `ProcessExit` is now `Budget` or `Capacity`. Enum
symbols are part of the declared type and JSON carries their spelling.
Instantiating a Process brings its exit type into the plan even when its
output is drained. The debugger's retry fixture also declares that type
structurally. Against `863884ab`, these are all the changed hashes across
170 tracked sources and 79 language witnesses. No check verdict changed.

| Program | Before | After |
| --- | --- | --- |
| `bench/vibe/fixtures/dry/T02-critical-triage/attempt-2.rkg` | `a2716d750b48c6ae1586084a2ed7dbf55ab3107dd8a31f3e52cce1bb55a4929c` | `6044f5a1a4fa9c3746b67ef1329b27c0c19a38c81f8af2596107a17bb3d4a5de` |
| `bench/vibe/tasks/T01-log-relay/reference.rkg` | `68bae7c071ac213210e67a1a3f98a8e56f2b53bb0dafb02d3da8970562ce3bd5` | `6d07dd36322c5f93e8fcb5ac7a4378456b6ab3e4d1db7840c40bbc19caf2b79c` |
| `bench/vibe/tasks/T02-critical-triage/reference.rkg` | `a2716d750b48c6ae1586084a2ed7dbf55ab3107dd8a31f3e52cce1bb55a4929c` | `6044f5a1a4fa9c3746b67ef1329b27c0c19a38c81f8af2596107a17bb3d4a5de` |
| `bench/vibe/tasks/T11-export-budget/reference.rkg` | `4a370090bcd8425fd5a509817a1e92d8dc78f89dd7dad0bc209d6cbd36d603de` | `fe013e6bfb6005f32e4658a9a75a4f3755af757ff5a294c0c1f813c568ff7a39` |
| `bench/vibe/tasks/T12-alert-fanout/reference.rkg` | `be88e16cde3f3d1452af637163eb933ad243002c1186a30804b8f015e92c6255` | `7b473191defb96ae7bc3c8a7c67320ed6f37d8f8016ceb641a67b6b743f10f2b` |
| `bench/vibe/tasks/T14-extract-payload/reference.rkg` | `81a77e04213f369b50dde5787b546aa2fbcef2a1851fe6d46e1e3f12eb0c0efa` | `caad06df20649552f4899f7a9e71dbf5c9d23443e528be7afa09bbc5662afaf7` |
| `bench/vibe/tasks/T20-export-recovery/reference.rkg` | `65bcf109e35782e6fd27e1e784e2592fe59c94ca711b136f3733cba11b59eb77` | `22c4f27562b7df746abd60c71835a36a5ddb1e2fd68e65e877e61f2e7619205b` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-088-stale-now-in-a-fake.rkg` | `a4ffa51990a727b6c191323ea1237081112ac60188bb75035cbdbaf9a9a45fef` | `3e01326c9fae04648c39176785c3eccb040560579a4f4f4abd66a30ea45959d8` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-092-expect-on-exit.rkg` | `a4ffa51990a727b6c191323ea1237081112ac60188bb75035cbdbaf9a9a45fef` | `3e01326c9fae04648c39176785c3eccb040560579a4f4f4abd66a30ea45959d8` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-164-session-mock-in-one-advance.rkg` | `62908872021da3305c1221a924e99d8774b1ce16e35674a8c0bdc627b4970a4d` | `4b2b390c10ab9cc47563f92de0731ba4e904a10c5cac2e0957b72d43c2394969` |
| `crates/rastok/tests/fixtures/alpha_0_1_1/R-169-join-process.rkg` | `87709d5d8e691d0af30ede845cb6b6f2440c6a58b6d53a12978ec9d888e0e6a7` | `a3f3fa876a900163d6cd573380af7cf6dd589089fc0f0de449db865dd30cea21` |
| `crates/rastok/tests/fixtures/echo-roundtrip.rkg` | `a062a5a89b3514eda407523eca54910ec81bdcbc613d93f1f7be36f903ba90a1` | `9ba2a599be4fa4586f4e5caa737849b3e343a968d38a7eb99e3aa57475e105cf` |
| `crates/rastok/tests/fixtures/m0-probe.rkg` | `8c9e6e6f71ccd91cb167e5ec2c448d65d3345912647b9a490941111d6ac5f125` | `303c789ef093658fd018a15362290e7b58b9c64a341aa57727cbf080442971a2` |
| `crates/rastok/tests/fixtures/ui-two-retries.rkg` | `77e447871181a57123a9c5f6b6aee5d87744d5832bc720a9a079081641addc8b` | `cdc8422516a85a990b964be540d4d61d5405a1eea292e72e1ebaa1803e40eb51` |
| `docs/examples/codex-websocket-gateway.rkg` | `ba7ca75e7c0e7d70225e5be125a574ee05a969090630e0d2c3a4693efd6c141e` | `83587b0126b75266ee560e1c2f1d66e852c474e4cdb59b2a2f6ffbc2054e03d6` |
| `examples/agent-chat.rkg` | `6eecdcc90adfea9ff8c7a46352055d0a1788fd409920f0007dc8f1a83fb20d85` | `aa16fe5ffdef10295357a693ed33001cf3c671539c3d8fe3651aef481f7b9d42` |
| `examples/agent-dialogue.rkg` | `29ccff29c4e517630244c2c2ce2ea01ce52e07a2dc2ecfd48a1c023f534bfff7` | `50fb5b004e35b5c06f9d4f10167cb957c3b65caf76b9446efe83066f45263281` |
| `examples/agent-gateway.rkg` | `ac6c4c2d255b18e2190c317d4714b1594ce3305770f86dc1d982c53699dc88de` | `09b7386ab91cea048faf6c0cf63cfe38a07c984f2572d85800e25c600eeb03ae` |
| `examples/csv-count.rkg` | `b021342e17286a4304d07d22795f5ab9f7654fc885fe8b57ad22e90d8c5821ef` | `1c05075a1714065a23b59efddcffc9e26ecf3618ddee3760216b2944f32277ed` |
| `examples/echo.rkg` | `a062a5a89b3514eda407523eca54910ec81bdcbc613d93f1f7be36f903ba90a1` | `9ba2a599be4fa4586f4e5caa737849b3e343a968d38a7eb99e3aa57475e105cf` |
| `examples/jsonl.rkg` | `975d65567cdc336dc81fb90e3e6b595a1fb6b9cad78f1fc88e8de8f70626f2da` | `8a3319716d854843bb67ad2c3cea45747767ff808eb924f3c8f0b603cf5d64f1` |
| `examples/keyed-retry.rkg` | `a6e528bbc1a7f1ecd9cfed6773a2bba1fc6f8342350821f799b623f140309510` | `c751058a3ed0253b05373a1955404b4fe6683ecd8ba7ed98790863abfd6bfc06` |
| `R-001-b` | `1ed2bf93637eabe70b6a0d71c6f6778342948919481a39dda84e962e596e3c9f` | `c76b127169833265a96695aea52658d7f129ce5ceefe0d36db1963c2d6fdd147` |

In each of the two `keyed-retry` reference traces, two Retry parent
identities carry the new plan hash. Only those two byte strings and the
resulting trace seal differ; no delivery, outcome or logical time changes.
At the Process exit rename, across all 152 traces generated by the 82
tracked programs with executable Labs, the only other differences are the
two scenarios of R-088 and the one scenario of R-092. Each carries the
new plan hash once in a Retry
identity and consequently a new seal. The other 147 traces are byte-identical.

The Echo and JSONL package goldens and the embedded Echo package carry
the corresponding types and hashes above. The three-attempt embedded
Retry workload also instantiates a Process: its package hash moves from
`8c00aa243cabc19a475d505cb2a5882a96055a03e89b5200a3f882cc9569ae54`
to `95058453a53f2f5deb63a70c03e77099f6ff2b9da69cb71c0bea59b541db8f40`.
The package encoding is still version 2.

The spelling of `@sensitive` does not enter the plan. Its three levels keep
the same protection codes (1, 2, 3). The regression that changes only
`confidential` to `Confidential` on a string input keeps the hash
`9122563cd52e8dba0fcabedefef0fbf3879cac7e3859304f379e4067bfc23e87`.

## Named routes for lost answers

`W-MATCH-CATCHALL` is a warning; it does not enter a plan. Naming the
cases in four public examples leaves all 19 scenario outputs unchanged.
In the two HTTP examples a previously unconditional exit wire is now a
match: every case still reaches the same Operator, but the checked plan
records which cases the route accepts. These are the two hash changes
relative to the Process exit rename (`eb9ad0d3`):

| Program | Before | After |
| --- | --- | --- |
| `examples/agent-http.rkg` | `73c6d8010a4a1406c5bb5c84f35643707ba38ebb551b6a6f00720e9bcb69a5c0` | `bd9ff1b913ef94b574459c6b8935bc8a141cbb6b951015107d7ca3e4c23525d5` |
| `examples/webhook-to-partner.rkg` | `66a99c4db4b2f9a382e09c191872ff82d752e38c7230afbf296b144707654bf8` | `1b6f18931cccf4b28c0ead16785f6972a1376c10b63789c86661994e3337382a` |

`file-pipeline` and `keyed-retry` already matched on the exit. Listing
the remaining cases preserves their resolved routes and their plan hashes.
All 13 traces of these two examples and `agent-http` remain byte-identical.

Across the six webhook traces, 134 of 140 records are byte-identical.
The six changed records differ only in the plan hash of the Retry
`Opened` fact; replacing that field reproduces each new record byte for
byte. Only the five corresponding trace seals change. No delivery, time,
outcome, operation id or envelope id changes.

| Webhook scenario | Records | Changed records (zero-based) |
| --- | ---: | --- |
| `duplicate` | 44 | 12, 38 |
| `http_500` | 23 | 12 |
| `invalid_payload` | 9 | none |
| `nominal` | 18 | 12 |
| `partner_dead` | 23 | 12 |
| `timeout_then_success` | 23 | 12 |

Together the two changes above alter 24 of the 170 previously tracked
program hashes and one of the 79 additional witnesses relative to
`863884ab`. No check verdict changes. All 152 scenario verdicts are
unchanged: 142 traces are byte-identical and the ten differences are
the five Process-related traces and the five webhook traces listed above.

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

## Gate 2: an authored lifetime for each keyed owner

The baseline is `d3114cb3`. An explicit `persistent` lowers to the same
policy as an omitted lifetime did at that revision. The source check for
an empty instance emits a diagnostic, not a plan instruction or journal
record. The package and recording stay at 1 and the six Contracts at `@1`.

The type and lifetime witnesses above retain their hashes. The two forms
with pre-rename spellings still refuse. Among the keyed regression programs,
the persistent approval join keeps
`8ec7e63df87a1aac52fd6e1c10b96bb4663bee788ae9e4e5e8e4bdfea362c5c6`;
without the lifetime line, the same source is now refused at check.

Of the 17 published sources listed for gate 1, only these three change
semantic hash. The other 12 executable sources keep their hashes; the
two historical sketches still refuse for the same reason.

| Program | Before | After | Why |
|---|---|---|---|
| `docs/examples/expense-approval.rkg` | `ee970253d5ab95691c6165a56fd03e0fb480357147ca81afd2ea87cc1f798c94` | `e5b0731d4d14d3b45e65357b4d2b290d24003fbca930912e9279369cc3919cb1` | Both decisions stop the request instance after emitting the result. Only an unmatched request waits for the existing 48-hour bound. |
| `examples/webhook-to-partner.rkg` | `9a9eac02bc87dbaccce163954edee0b2d2788c76749ed710258e25a52ab48a88` | `66a99c4db4b2f9a382e09c191872ff82d752e38c7230afbf296b144707654bf8` | `deliver` no longer retains every event id forever. It uses the same five-minute idle policy as deduplication, long enough for the configured retries. Its outbound Call has explicit one-second drain and settlement budgets. |
| `examples/agent-http.rkg` | `09af51bcfa63123b15fecff35ddc2c1c44a2931e05e23fdf2fa734239f18963e` | `73c6d8010a4a1406c5bb5c84f35643707ba38ebb551b6a6f00720e9bcb69a5c0` | Jobs reuse their session. After two hours without an admission the session begins closing instead of retaining its key forever. Its outbound Call has 30 seconds to drain and 5 seconds to settle. |

The five webhook scenarios that open a partner Call first differ at record 12:
Retry records the original plan hash. In `duplicate`, the scenario also
advances five minutes. The delivery Graph closes and the repeated event
opens a new generation. The rejected payload never enters that Graph or
opens a Retry operation. It keeps its reference byte for byte.

| File under `examples/traces/webhook-to-partner/` | Records (before → after) | SHA-256 before | SHA-256 after |
|---|---:|---|---|
| `webhook.duplicate.rkc` | 36 → 45 | `527591bdd80365b2fa13fea71942a7b50681fb7576400449be162f09166ddbac` | `33e1b1ba9e4693340876fbe2b2659f8b831a58e578188d68fe99e3351691eece` |
| `webhook.http_500.rkc` | 24 → 24 | `e9db5643cef95f39af69e8cfbefe4ff7eead14812db22febd87feebe9b7905d4` | `f57e189a865d241898f48224b246e9dfacf9a3daed444881d085f23950479458` |
| `webhook.invalid_payload.rkc` | 10 → 10 | `9ec69e3933fd954c05566d22d62321e3ec6f5b0488419f5c27189ccec0dc7011` | unchanged |
| `webhook.nominal.rkc` | 19 → 19 | `6d9936a4df86bb4b3a1cf5fd8f1609f7fa35b811a73a1e18a249d5b066c60f11` | `e2c952d172748c8934cb12b2fec1c49136c13b38ce46c934f7f3262203c6102a` |
| `webhook.partner_dead.rkc` | 24 → 24 | `d92633f80c9abc1c0ed7840e37e17bc298c805e491d60b0fa40b8b5b0a08a508` | `6225adb2a6191882ebec6ec98d2c7c43acccf8440c4e4a8d47d64b06a731dcc2` |
| `webhook.timeout_then_success.rkc` | 24 → 24 | `3d21f5e7aec4358771ffe0aba21884743b3918ec12719fbdfcde7fad423fca9e` | `22394c4d5dbb2e54270189cf09c738731c0e26d033b8e4a5682348b258a89716` |

The six `agent-http` traces were regenerated. None reaches the two-hour
deadline (the longest advance is ten seconds), and there is no Retry to
record the plan hash. All six therefore retain their causal records and seals.
A separate Lab check at the deadline observed the idle session stop and
the next job start a new generation. Activity on a different session did
not extend its lifetime.

| File under `examples/traces/agent-http/` | SHA-256 before and after |
|---|---|
| `responses.http_errors.rkc` | `efd427b7b83f90d3fb085f4302fb1843c0316f7d506c82a2d5a3afee845e154d` |
| `responses.missing_usage.rkc` | `c6dd1c4a6f646e1e20124e47e2c3bf43314643c8e8f3578fd777604e941046b9` |
| `responses.observed_zero.rkc` | `fa75054414443b2cca1c52e7f8020d49cee34ea1c60b9533360026ff13693144` |
| `responses.schema_failure.rkc` | `030b18b5ca5d83031d40ba356f5420fdb87b8b0194d84aa17063968828246249` |
| `responses.transport_failure.rkc` | `e86b6c65515e4979f206da33716735f604aeaf274c9f0ee1abac51dfa6c9ba1b` |
| `responses.two_sessions.rkc` | `080e1fdf743e45388100c909ccee450c1c30c60d5f674abb8b630c62121323a4` |

All other scenario reference files and all reference plan packages are
byte-identical to the gate 1 tree.

## Gate 3: rendering and the package version

`string(x)` is function 8, following `has` (7). Codes 1 through 7, all
expression tags, existing key reads, and all six Contract ids stay as before.
The two source-rename witnesses still have semantic hashes
`af777f37a5b2e37c93bcbe68bf9e2f97afe86bb012f14612b99338e0c767d953` and
`74a24f9a72863deb60b009b164e177eb5cf77dd8e59d495f3c3db0eb290ab5fb`.

Relative to gate 2, none of the published examples uses the new function.
Their semantic hashes also survive the correction to duration parsing.
The exception is a program whose plan seals a previously misread duration:
its reduced nanoseconds change, and so does its semantic hash. No timestamp
or duration tag changes. Each component is exact in every unit; a fractional
nanosecond refuses instead of being truncated. Every representable duration
round-trips: `duration(string(d)) == d`.

| Duration witness | Gate 2 semantic hash | Gate 3 semantic hash |
|---|---|---|
| Three constants, `4.1s`, `4.1ms` and `1m4.1s`, compared with their integral spellings | `126063d4b13be7b1815e05a887053cf83e44b1b73a2a59943c6ef2f5ed1526a0` | `8e765640ee32e0688ea018b552c26aaf6401503d428d5bb66a0c7551936eaaf2` |
| The constant `9223372036.854775806s`, checked against the sum of its exact seconds and nanoseconds | `0ab5fc37047dc694b8a9638589b1b2658b89d415670650fb8b77cd64eaf6681d` | `b92644e508448a52ba4594a0e7b1b6f30043ab7e1c4562cc016fa73e849c7e3a` |

Both witnesses compiled on gate 2 but failed their equality scenarios;
both now pass. A duration parsed from runtime input changes its value when
the old reader was wrong, not the hash of the unchanged expression.

Within gate 3, rounding a computed `float` at rendering time leaves the
division witness at `c18a2113e2a946b7e2635b2925333c8b4434a350568ed6f7abd3b8625b1ee5f8`.
An explicit assertion must remain distinct from that rounding: for a
single `double` input rendered by `string(data as float)`, the witness
changes from `aba03d8476711bead107fe17b0967ef34c04588ef39e3926fe778b39d71d41ce`
to `e1c6712d414bf24ded6d973d4ebc115f49f4b8bad4541f79e019d8ac1c4bd5c1`.
Its checked assertion stays inside the render-width marker. Neither
witness was accepted on gate 2, which had no `string()` function.

For each package witness the independent reader recovers the original
semantic hash and the body compares byte for byte. The package version,
which is covered by its checksum, goes from 1 to 2. These are the stored
checksums in field 4, not hashes of the hex fixture files:

| Package | Body bytes | Format 1 checksum | Format 2 checksum |
|---|---:|---|---|
| Echo (test and binary spike) | 934 | `55cf2436f9ca2ea1e04f267400bddd2fa77a2233affa237848ba54d619c75ef0` | `f3b6db0e4a5234d7c5db47d9c2e1c7947219dd8b7d9e01ad93488aa16b2d6a90` |
| Gauge | 230 | `f0d9ec598d9d3623678f896603430bef8cbab3ed76a0091a0604f8584b55b4a3` | `a14d1fda4e89081bdd9065b798cc74ed6615b8a7c6b6fef3c615048055f7da09` |
| JSONL | 979 | `e86adb758f6f55b53ff889001ed2e043c1627f86fc989cf2018cf587d31094c5` | `ed5aff48c86234e4a159dfbd6d76abdb033f813161506e2ecb1008f3ae7996bd` |

No reference trace is re-blessed. A recording's version-1 header already
represents its package as an opaque byte string; no field or record grammar
changes. Old recordings are not silently compatible: a version-1 embedded
package is refused by the plan reader, not by the recording header.

### Persistent instance warning witnesses

`W-EMPTY-INSTANCE` does not enter the plan. Two test fixtures now declare
`persistent` instead of a 48-hour `idle` lifetime so they can demonstrate
an instance that does not close on its own. Only that authored change
moves their hashes; the old and new checkers agree on either source.

| Fixture under `crates/rastok/tests/fixtures/instance-birth/` | Idle | Persistent |
|---|---|---|
| `join.rkg` | `b37a11fcd7ffa8df447ed71bf37d147e8a7712af837dbaa372c2f5702b1662a8` | `8ec7e63df87a1aac52fd6e1c10b96bb4663bee788ae9e4e5e8e4bdfea362c5c6` |
| `note.rkg` | `ec0a4effa5e93fcf966583ffa120e9d99113040e59a3e1bb844ff65009d8d0a3` | `cca682792359524ec4e294a5e7c7f68a4adf5424e3646c82c4a70361d57deee3` |

## Gate 4: proving reads and handling absence

Against gate 3 (`da980430`), 15 of the 17 published sources still check;
the other two remain refusals. Only the two published plans below change
hash. The change to `agent-gateway` is confined to its Lab. The File
example is unchanged: the declared type of its producer proves its path
setting without a new expression. The two rename witnesses and the three
existing guarded-read and closed-match witnesses keep their hashes.

| Source or test witness | Before | After | Why |
|---|---|---|---|
| `examples/agent-chat.rkg` | `b6871786eb9c0e1c52f0ab12816c34a357b04761b9f85dd229d015947ee65caf` | `2d223f6e218a42204ff7bd3214320832160d9a9944c29a145314a29ac68e35fa` | The request handler reads possibly absent JSON members and tests the selected nickname and RPC object. |
| `examples/jsonl.rkg` | `21d029fd305c7c7612d078ef59fd22a9038a5d1c2ee04826ba0f22ba4822e33d` | `975d65567cdc336dc81fb90e3e6b595a1fb6b9cad78f1fc88e8de8f70626f2da` | The classifier reads the optional `status` and `value` keys of a variant map. |
| `N-read-inside-a-tested-input` | `bb4df46632c5c4febfa022ac3fbbfb57fbab93d87df8416b6fa04075c6bf4f96` | `50d03bbc5d5910d51d827cd15e058b87d93bf464f661db633e5e634e91b8832d` | Narrowing proves the container, not the presence of an element or key. |
| `R-086-integer-to-decimal` | `f85b9b4cb60484bb1201d2902f3647dc98a03a8354a5976876b80bcf3ef278ec` | `5469383075bc1c0b1a739648cc5068ea13af855ff7fef7bf6fdffd4e38575eaf` | Positive type tests prove that both live values fit the declared decimal. |
| `R-169-join-keyed-and-bounded` | `740a0f116a2d440e2bf0258ef0c8cf1e5969f748b7a3e75f6191ff96622d5f14` | `794575448e6cf2db15935ccad9a1ae907fd1386bdd5a876735cbf98913eb8493` | The key explicitly uses the envelope's own id if the parent id is absent. |
| Declared `Price` round trip in `literals.rs` | `846ad0bb0c7d3f2132d991c2d514e44bb0ca11aeb91083433f53ff2081464dc8` | `9404632b4617bca2e1e9d4a44c34af5418748b6416b92571a3da98379e412d2f` | The constructor on runtime text and the `as? Price` test preserve the round-trip law. |

The unsuffixed and suffixed integer-literal witnesses both produce
`22a15fa20702d2128c6110108cd1fafb51166c31fd22e511c5ce172d6002de13`.
Route proofs do not add instructions to a plan. Existing expression codes
keep their numbers; see the [registry](plan-package.md). Package format 2,
recording format 1 and the six `@1` Contracts do not change.

Only the JSONL reference package changes: its body grows from 979 to 983
bytes. Field 4 goes from
`ed5aff48c86234e4a159dfbd6d76abdb033f813161506e2ecb1008f3ae7996bd` to
`083d65d972912fd157b331b8b4e1dd98540424d078b1a26d2a28335636194210`.
Its causal trace and sealed request digest still match byte for byte.
No reference trace was regenerated.

In the gate 4 review, none of the 149 previously tracked `.rkg` sources
changed check verdict, accepted hash or scenario verdict. All eight gallery
trace sets still compare. A new one-Operator witness with `uint` input and
the expression `data == 7` illustrates the intentional change: the old
plan compared different carriers and returned false for seven; the new
one contains the same unsigned literal as `data == 7u` and returns true.
Its semantic hash changes from
`a9df7fca05a64552a8a9d4f861b6de9fcfb58887b4343a0f23a588419ee78dce` to
`da5d23cc489d37fce44a9414f76eec05f6ea91f00850ede515322b3991284d5a`.
Neither the operator codes nor the package and recording versions change.

Against `2579708a`, all 151 previously tracked `.rkg` sources keep their
check verdict, each accepted hash and all 128 scenario verdicts. The 118
causal traces from 58 successfully simulated sources are byte-identical.
The new optional-integer witness changes from
`61fefd6a3014df7f32df93c36f93002757e93431393c9367a0f691115a02cab7` to
`bf754839f45da763ddfdde2207b9abd7d180934996ee0fe45fa2d9500e796d5c`:
the literal in `data.ou == 7` is now unsigned, exactly as in `data.ou == 7u`.
Its scenario changes from fail to pass. The graph-field witness previously
had no accepted plan; its hash is
`40e0dd4e677c96248f6d87aec82ac1d19da2d5a6e0e72d2da05f69a04d214b20`.

The exact-number witness compares an integer from each carrier after
conversion to `number`. Its hash changes from
`65bc7662487d84eb0957f475b49ab640606d1fa5a1b2ef3de618dafecaa5ff77` to
`dddc3ef08b179540af67cd763980f4f2d0d3831eece291f1caef90f4d3729dec`:
the checked comparison now records its numeric domain. No existing operator
or value tag is reassigned. No golden trace is regenerated.

Against `557dd080`, all 153 previously tracked sources keep their check
verdict, all 95 accepted hashes and all 130 scenario verdicts. This includes
the 17 published examples (15 accepted, two still refused). All eight gallery
trace sets compare, and the 120 causal traces from 60 successfully simulated
sources are byte-identical. A `val` annotated as `number` keeps its declared
type even when folded; an unannotated `7u` still infers `uint`.

Against `4f181f26`, the exact-number witness alone changes hash, from
`dddc3ef08b179540af67cd763980f4f2d0d3831eece291f1caef90f4d3729dec` back to
`65bc7662487d84eb0957f475b49ab640606d1fa5a1b2ef3de618dafecaa5ff77`.
Its two comparisons use ordinary equality and inequality again. The
operand types are derived from the typed expressions, not new HIR operators.
All 154 tracked sources keep their check verdicts, including the 17
published examples; all 131 scenario verdicts are unchanged. All 121
causal traces from 61 sources match byte for byte. Nothing was reblessed.

## Gate 4b: lossless numeric conversions

Compared with gate 4 (`04370fea`), all 154 tracked programs retain their
check verdicts, warning codes, 96 accepted hashes and 131 scenario
verdicts. This includes the 17 published examples. The eight gallery
comparisons pass (29 scenarios); all 121 causal traces from 61 programs
are byte-identical. Neither a golden nor a published example changed.
The source-spelling and lifetime witnesses at the top of this inventory
still have the same hashes. Package format 2, recording format 1 and the
six @1 Contracts keep their versions.

Source-level common types and checked conversions can affect a plan's
identity when they change its inferred expression or type. No previously
accepted hash changed in the measured corpus. Two further conformance
programs keep their hashes but change verdict: computed binary32 results
can now be emitted, and signed and unsigned sevens in a variant now compare
equal. A regression test for two declared decimal scales now expects
equality by value rather than inequality by scale.

An independent float-width probe retains hash
`3ae13b66067285b73e3faef5a16886d2f4dbbb7cae5171958394d585196c5bed`:
the binary32 value displayed as `0.1` now widens to a double displaying
`0.1`, not `0.10000000149011612`. The wire test compares the sealed bytes
and envelope id at the emitter, at both receivers and across a recording
round trip. Reading at a wider port does not rewrite a journal record.
In a separate direct `float` output to a `double` App port, both binaries
seal the same four causal records. Replaying the earlier recording now
prints `0.1` at that port, just like a new run; the stored emission is
unchanged.

Outside the tracked corpus, the wider-union map witness (R-236), using
the current `string` spelling on both binaries, changes from
`83b4af5cee232f61778f12e7b8c2320fc5cf3e16809be706900db4090a518ff7`
at gate 4 to `9e6d983c2ec69d94720a07e42b9fe3a443674e117c43098ca274673c2f18e1cd`
at gate 4b. The map branch constructs its optional values before delivery.
Two of its four scenarios previously faulted; all four now pass.

Against the reviewed gate 4b (`4ad84f7a`), checking members against a
declared destination preserved all 140 accepted hashes and 202 scenario
verdicts across 303 sources. The existing integer-peer witness retains its
`long` branch marker. All 121 causal traces compared against gate 4 still
match byte for byte.

## Gate 4c: numeric source widths

| Tracked source using `uint` before the change | Migrated spelling | Semantic hash, before and after | Reason |
|---|---|---|---|
| `checked-numeric-casts.rkg` | `ulong` | Unchanged | Checks the largest unsigned integer. |
| `contextual-numeric-literals.rkg` | `uint` | `0235ef86940bfaa63117c75d679e5020ed172823f4b1e057be09050acb2146d0` → `c7a349d5e4297041635181ec7209242c950fd693c87cd1a3418429b87387636d` | Exercises contextual literals; all values fit 32 bits. |
| `exact-number-equality.rkg` | `uint` | `65bc7662487d84eb0957f475b49ab640606d1fa5a1b2ef3de618dafecaa5ff77` → `25f68a9baeb55457325a65ef1ea81345f1dd40b266331ac9227578e44678e717` | Compares small exact values with different carriers. |
| `integer-destinations.rkg` | `ulong` | `22a15fa20702d2128c6110108cd1fafb51166c31fd22e511c5ce172d6002de13` → `36a8ca5841df7fcf01a72b6ec09b7cfdf9939640c4873bd9dae5a6396affc6c2` | The declared domain stays 64-bit. A folded small unsigned constant now needs a width witness on a read of the declared binding. |
| `integer-peers.rkg` | `ulong` | Unchanged | Keeps the 64-bit peer and its explicitly suffixed plan witness. |
| `optional-integer-peer.rkg` | `uint` | `bf754839f45da763ddfdde2207b9abd7d180934996ee0fe45fa2d9500e796d5c` → `6a31b6045fdb03b402b46a43461f351a8c85a3a698e76dad7e23673eaa5e308b` | Checks presence and absence with seven. |
| `refused-numeric-conversions.rkg` | `ulong`, `uint` | Refused before and after | A computed unsigned 64-bit value cannot meet a signed integer; minus one cannot enter either unsigned width. |
| `variant-numeric-equality.rkg` | `uint` | `13ea59523dfccd14b062492976c6a2b642def315e49d0d729e5bbc4a65162c4d` → `a209d84d22de58eea0c0f908cc4b26ccf29de78a2da54fa1b18650be82615dd8` | Compares small unsigned values erased into a variant. |
| `ui-two-retries.rkg` | `ulong` | Unchanged | The Process overflow limit remains a 64-bit contract field. |
| `agent-http.rkg` | `ulong` | Unchanged | Published token measurements retain their 64-bit domain. |

The two published programs that changed from `bytes` to `array<byte>`
keep the same compact type and semantic hash: `file-pipeline.rkg`
(`850c57014dd9a7240ea670306bbdef0040e96ff2d78bfebfde32938a9ef9d44d`)
and `agent-chat.rkg`
(`2d223f6e218a42204ff7bd3214320832160d9a9944c29a145314a29ac68e35fa`).

The bounded Content-Type changes the final hash of `agent-chat.rkg` to
`6eecdcc90adfea9ff8c7a46352055d0a1788fd409920f0007dc8f1a83fb20d85`.
Its `asset("agent-chat.html", "text/html; charset=utf-8")` records a
`string(255)` metadata write. Removing only the media-type argument in
both revisions gives the same hash,
`8b2b0b12e6982c6f43f10c6558f885b4e3e4d89b05f2a9603b30de7bde2e7d89`.
All three scenario traces remain byte-identical with the argument present.

The `base64!("image/png") { AAEC }` witness changes from
`ee1dab9e3c3fd1924534c5709983f4e4d7c0d80140760f55520ebeafb3262f36` to
`ea22f40b866723eb30fae85cca9258539a670f5a660d72a70267e04499b6dbc0`:
the authored metadata write now carries `string(255)`. The media type and
binary payload themselves have the same bytes. An authored parameterized
Content-Type of 257 characters previously compiled
(`fd4c04dbbe211423141367a5ae670d93d4eddd8a6388ae3b4e8ea6b682234178`);
it now refuses at check because the limit applies to the complete field.

The `HttpClient` contract witness replaces its MIME constructor with a string
literal checked against the bounded request-header field. Its semantic hash
changes from `5709aa5ae68fbb2175be2aa3a0937902927be8f2c5feff4fe1be9d05890d8629`
to `434e357af935e68e8ca147e89d3e4d510af6fee33342a24ca7b927fe02a125b6`.
The companion `HttpServer` and both WebSocket hashes stay unchanged.

On the 4b sources, changing **only** the schemaless JSON number reader
left all 101 accepted hashes among 160 tracked programs and all 140 saved
causal traces unchanged. A control that emits `json! 19.99` has a different
carrier: its hash changes from
`99c1865c72ddb7469d0371bbd5849c28a1eb40fb5803fc8d93359959ab320c14` to
`2819ec97183e96e38a5339c6ba6dcf12bbe51dc1e63153493f06bd1af43217bf`.
Its one scenario still passes; the SHA-256 of its trace changes from
`d9ae9f40f7e74bc8705151b6ba0fed7d9fec8ab80599d8a23b346efb20e29dda` to
`c71e45528624fc758b875f16dcbad4051ef8b4b915ff838fc8048112eeb9231d`.
The package and recording already distinguish a decimal from a double;
neither encoding needs a new format number for the reader change.

### Collection membership

The new `collection-membership.rkg` fixture has semantic hash
`6c32229956a3c3d228494ff8db1959bb8f1d84b6d2e294bb7bf2f69b9d022440`.
Its two handlers use the new binary operator code. The previous reader
refused `in`, so this program has no previous hash.

### Schemaless JSON replies

The Lab projects these mock replies to the JSON wire representation. A program
that reads a record from such a reply now converts the object explicitly.

| Program | Before | After | Why |
|---|---|---|---|
| `examples/agent-dialogue.rkg` | `50fb5b004e35b5c06f9d4f10167cb957c3b65caf76b9446efe83066f45263281` | `8381f08f18ed5054e37e3aab45c3274b23a41c3fb554a7f994fcb8bb3a13ba9a` | A line or typed turn becomes a wire message; the response adapter builds a reply. Both scripted-model traces change at ingress. |
| `examples/keyed-retry.rkg` | `c751058a3ed0253b05373a1955404b4fe6683ecd8ba7ed98790863abfd6bfc06` | `98f50438c7e3285ad952d34f94123cf760a8e4f60f14f6ef9446ad9ccc373b1d` | A checked conversion reads the answer. Both two-tenant traces change at the Retry parent identity and carry JSON objects on the return wire. |
| `R-164-session-mock-in-one-advance.rkg` | `4b2b390c10ab9cc47563f92de0731ba4e904a10c5cac2e0957b72d43c2394969` | `20d863cb484d32eb062ead5d7ad8eedec671eed697a19edfce25f796f3569d44` | The resident session converts a JSON line before inspecting its fields. |
| `lost-answer-readback.rkg` | `7ea1fa489a0aec878721d0a47417935d9fb31a0fcddd69fbed9e88066f10b4b8` | `19603dea1d13caf663622c5ed99fc359e6ec98b1c9f4d4f92b60d09216857f8d` | The readback converts the JSON receipt before retaining it. |
