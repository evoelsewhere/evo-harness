# Endpoints of one's own — Tasks

| | |
| --- | --- |
| Spec | [spec.md](spec.md) |
| Plan | [plan.md](plan.md) |
| Updated | 2026-12-26 |

## 1. Phases

### Phase 1 — Engine

Done when: an endpoint saved over the protocol answers a chat over each API.

- [x] T1 [FR-1 – FR-8] Tests against a local server for each API — `crates/evo-engine/src/own_endpoints/tests.rs` — check: they fail without the module
- [x] T2 [FR-3] Requests without a credential — `crates/evo-ai/src/providers/`, `crates/evo-runtime/src/provider/factories.rs` — check: `an_endpoint_without_a_key_needs_none`
- [x] T3 [FR-1, FR-2, FR-4, FR-8] Check and store an endpoint — `crates/evo-engine/src/own_endpoints.rs`, `crates/evo-engine/src/provider_settings.rs`, `crates/evo-runtime/src/config.rs`, `crates/evo-runtime/src/provider_catalog.rs` — check: T1
- [x] T4 [FR-6] Show the entries of `models.json` — `crates/evo-engine/src/own_endpoints.rs` — check: `entries_written_by_hand_survive`
- [x] T5 [FR-7, NFR-1] Find and test, beside the chat — `crates/evo-engine/src/modes.rs`, `crates/evo-engine/src/modes/settings.rs` — check: T1
- [x] T6 [FR-5] Every engine and `evo` follow — `apps/desktop/src-tauri/src/supervisor/settings.rs`, `crates/evo-cli/src/login.rs` — check: `an_endpoint_added_in_the_app_works_here`

### Phase 2 — Settings page

Done when: the form does all of it, in light and dark.

- [x] T7 [FR-1, FR-2, FR-7] Rules of the form, tests first — `apps/desktop/src/lib/endpoint-draft.ts` — check: `bun test src/lib/endpoint-draft.test.ts`
- [x] T8 [FR-1, FR-4, FR-6, FR-7, NFR-2] The form and the section — `apps/desktop/src/features/settings/sections/own-endpoints.tsx`, `provider-settings.tsx`, `apps/desktop/src/stores/provider-store.ts` — check: looked at with a real engine and a local model server

## 2. Verification

| Requirement | Test or check | Result |
| --- | --- | --- |
| FR-1 | `cargo test -p evo-engine own_endpoints` (`a_form_that_cannot_work_is_refused`, `a_change_keeps_what_it_does_not_name`); the page | passed (2026-12-26) |
| FR-2 | `every_api_is_found_tested_saved_and_used` | passed (2026-12-26) |
| FR-3 | `an_endpoint_without_a_key_needs_none` | passed (2026-12-26) |
| FR-4 | `secrets_are_never_sent_back` | passed (2026-12-26) |
| FR-5 | `every_api_is_found_tested_saved_and_used`; `cargo test -p evo-cli --test login an_endpoint_added_in_the_app_works_here` | passed (2026-12-26) |
| FR-6 | `entries_written_by_hand_survive` | passed (2026-12-26) |
| FR-7 | `every_api_is_found_tested_saved_and_used`, `a_server_without_a_list_says_what_to_do`; the page | passed (2026-12-26) |
| FR-8 | `ids_are_readable_and_free` | passed (2026-12-26) |
| NFR-1 | Code review of `modes.rs` | passed (2026-12-26) |
| NFR-2 | The page in light and dark | passed (2026-12-26) |
