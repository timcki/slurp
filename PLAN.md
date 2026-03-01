# Read Later Support - Implementation Plan

## API Research Summary

| Service | Auth Method | Save Complexity | App Registration | Token Expiry |
|---------|-------------|-----------------|-------------------|-------------|
| **Pinboard** | API token as query param | 1 HTTP call | None needed | Never expires |
| Instapaper | xAuth (OAuth 1.0a HMAC-SHA1) | 1 HTTP call + signing | Required + approval | Per-session |
| Pocket | Custom OAuth redirect flow | 1 HTTP call | Required | Long-lived |
| Wallabag | OAuth2 password grant | 1 HTTP call + token mgmt | Create in UI | 1 hour (refresh needed) |

### Recommendation: **Pinboard**

Pinboard is the clear winner for a headless RSS aggregator like slurp:

1. **Simplest auth** - Just a static API token (`user:HEXTOKEN`) passed as a query parameter. No OAuth flows, no HMAC signing, no token refresh.
2. **No app registration** - Users just grab their token from their Pinboard settings page. No need to register an app or get approval.
3. **Single call to save** - `GET /v1/posts/add?auth_token=X&url=Y&description=Z&toread=yes` — that's it.
4. **Well-documented** - Clean, simple REST API at https://pinboard.in/api/
5. **Natural fit** - Pinboard is a bookmarking service beloved by RSS power users (the same audience that runs headless RSS aggregators).

The others are significantly more complex: Instapaper requires OAuth 1.0a with HMAC-SHA1 request signing and app approval; Pocket requires a browser redirect flow (impractical for a headless server); Wallabag requires OAuth2 token management with hourly refresh.

---

## Implementation Plan

### Current State

Slurp's Fever API already has scaffolding for saved items:
- `Item` struct has `is_saved: i32` field (currently `#[sqlx(skip)]`, never populated)
- Fever handler returns `saved_item_ids` (currently hardcoded to `""`)
- The Fever protocol defines `mark=item&as=saved` / `as=unsaved` operations (not yet handled)

### Step 1: Configuration — `src/config.rs`

Add an optional `[pinboard]` section to the TOML config:

```toml
# Optional: save articles to Pinboard when marked as "saved" in your reader
[pinboard]
api_token = "username:HEXTOKEN"
```

- Add `PinboardConfig` struct with `api_token: String`
- Add `pinboard: Option<PinboardConfig>` to `Config`
- No validation beyond non-empty token (Pinboard will reject bad tokens at call time)

### Step 2: Database — new migration + `src/db.rs`

**Migration `003_saved_status.sql`:**
- The `items` table already lacks an explicit `is_saved` column in the schema (the struct field uses `#[sqlx(skip)]`). Add it:
  ```sql
  ALTER TABLE items ADD COLUMN is_saved INTEGER NOT NULL DEFAULT 0;
  CREATE INDEX idx_items_is_saved ON items(is_saved) WHERE is_saved = 1;
  ```

**New db functions:**
- `mark_item_saved(pool, item_id) -> Result<()>` — `UPDATE items SET is_saved = 1 WHERE id = ?`
- `mark_item_unsaved(pool, item_id) -> Result<()>` — `UPDATE items SET is_saved = 0 WHERE id = ?`
- `get_saved_item_ids(pool) -> Result<String>` — return comma-separated IDs like `get_unread_item_ids`
- `get_item_url(pool, item_id) -> Result<Option<String>>` — fetch the URL for a single item (needed for Pinboard call)

**Update `Item` struct:**
- Remove `#[sqlx(skip)]` from `is_saved` so it's populated from DB
- Add `is_saved` to all SELECT queries in `get_items`

### Step 3: Pinboard Client — new `src/pinboard.rs`

A minimal module (~30 lines):

```rust
pub async fn save(client: &reqwest::Client, api_token: &str, url: &str, title: &str) -> Result<()>
```

- Single GET request to `https://api.pinboard.in/v1/posts/add`
- Parameters: `auth_token`, `url`, `description` (title), `toread=yes`, `format=json`
- Parse JSON response, check `result_code == "done"`
- Log success/failure via `tracing`, don't fail the Fever request if Pinboard is unreachable

### Step 4: Wire Into Fever API — `src/api/fever.rs`

**Update `saved_item_ids`:**
- Replace `response["saved_item_ids"] = json!("")` with actual call to `db::get_saved_item_ids`

**Handle mark saved/unsaved:**
- Add match arms for `("item", "saved")` and `("item", "unsaved")` in the mark operation handler
- On save: call `db::mark_item_saved`, then if Pinboard is configured, spawn an async task to call `pinboard::save` (non-blocking, fire-and-forget)
- On unsave: call `db::mark_item_unsaved` (no Pinboard call — Pinboard doesn't have a "remove from read later" concept that maps cleanly)

**Pass config to handler:**
- Add `pinboard_token: Option<String>` and a shared `reqwest::Client` to `AppState`

### Step 5: Server Wiring — `src/server.rs` + `src/main.rs`

- Add `pinboard_token: Option<String>` and `http_client: reqwest::Client` to `AppState`
- In `main.rs`, create a shared `reqwest::Client` and pass `config.pinboard.map(|p| p.api_token)` into `AppState`

---

## Files Changed

| File | Change |
|------|--------|
| `src/config.rs` | Add `PinboardConfig` and optional `pinboard` field |
| `migrations/003_saved_status.sql` | Add `is_saved` column and index |
| `src/db.rs` | Add saved/unsaved functions, update Item struct and queries |
| `src/pinboard.rs` | New file (~30 lines) — minimal Pinboard API client |
| `src/api/fever.rs` | Wire up saved_item_ids + mark saved/unsaved + Pinboard call |
| `src/server.rs` | Add fields to AppState |
| `src/main.rs` | Add `mod pinboard`, wire config into AppState |

## Design Decisions

- **Fire-and-forget Pinboard calls** — The Fever API response should not be delayed or fail because Pinboard is slow/down. Spawn the HTTP call and log errors.
- **Pinboard is optional** — If `[pinboard]` is not in config, saved/unsaved still works locally (items are flagged in the DB), just nothing is sent externally.
- **No new dependencies** — `reqwest` is already used by the fetcher. Everything needed is already in `Cargo.toml`.
- **`toread=yes`** — When saving to Pinboard, mark as "to read" since that's the intent of saving from an RSS reader.
