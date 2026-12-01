-- 0023: the prompt cache outcome of each response
-- (docs/features/prompt-cache/spec.md, FR-6, FR-11).
--
-- `prefix_*` are short hashes of the request's prompt prefix parts (tools,
-- system prompt, model with its cache retention); never prompt text.
-- `cache_outcome` says whether the provider read the prefix from its cache,
-- and `cache_reason` why not: `first`, `boundary:<kind>`, `expired`,
-- `unexpected:<part>` or `provider`. Rows written before this migration keep
-- NULL, which reads as unknown.
ALTER TABLE usage_events ADD COLUMN prefix_tools TEXT;
ALTER TABLE usage_events ADD COLUMN prefix_system TEXT;
ALTER TABLE usage_events ADD COLUMN prefix_model TEXT;
ALTER TABLE usage_events ADD COLUMN cache_outcome TEXT
    CHECK (cache_outcome IN ('hit', 'partial', 'miss', 'off', 'unknown'));
ALTER TABLE usage_events ADD COLUMN cache_reason TEXT;
