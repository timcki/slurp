## Project Summary: Custom RSS Reader

### Goals

Build a lightweight, self-hosted RSS aggregator in Rust that serves feeds via the Fever API to external RSS readers (ReadKit on iOS). No web interface needed - the server is headless and solely provides API endpoints for feed consumption.

### Core Requirements

**Feed Aggregation:**

- Add RSS/Atom feeds by URL
- Automatic polling and fetching (15min intervals)
- Deduplication and storage in SQLite
- Serve items chronologically

**Email-to-RSS:**

- Generate unique email addresses per newsletter "feed"
- Accept incoming emails via SMTP or webhook
- Parse newsletter content and extract links
- Store as RSS items alongside regular feeds

**API Compatibility:**

- Implement Fever API (ReadKit supports this)
- JSON responses with groups, feeds, items
- Authentication via API key
- No read/unread state tracking (client handles this)

**Deployment:**

- NixOS service on bigchungus (Minisforum UM790)
- SQLite database in `/data/rss`
- Exposed via Caddy reverse proxy
- No web UI - purely API-driven

### Non-Requirements

- Web interface for reading feeds
- User accounts or multi-user support (single user)
- Read/unread state synchronization
- Mobile push notifications (ReadKit handles this)
- Feed discovery or search features
- Complex filtering or tagging

### Success Criteria

ReadKit can connect, fetch all feeds (RSS + newsletters), and display items - all without touching the server's terminal. Client maintains its own read state locally.

## Architecture overview

Looking at ReadKit's supported services, **Fever API** is the simplest to implement - it's a straightforward JSON API that many RSS readers support.

## Implementation Plan

### Architecture

```
┌─────────────┐
│  ReadKit    │──────HTTP───────┐
│   (iOS)     │                 │
└─────────────┘                 ▼
                         ┌──────────────┐
                         │  Rust Server │
                         │   (axum)     │
                         └──────┬───────┘
                                │
                    ┌───────────┼───────────┐
                    ▼           ▼           ▼
              ┌─────────┐ ┌─────────┐ ┌─────────┐
              │  SQLite │ │  Fetcher│ │  Email  │
              │   DB    │ │  (cron) │ │ Handler │
              └─────────┘ └─────────┘ └─────────┘
```

### Tech Stack

| Component     | Choice                   | Why                                      |
| ------------- | ------------------------ | ---------------------------------------- |
| Web framework | **axum**                 | Ergonomic, Tower ecosystem, tokio-native |
| DB            | **SQLite**               | Simple, NixOS-friendly, plenty for RSS   |
| RSS parsing   | **feed-rs**              | Best maintained Rust RSS/Atom parser     |
| HTTP client   | **reqwest**              | Standard choice                          |
| Email parsing | **mail-parser**          | Clean MIME parsing                       |
| Scheduler     | **tokio-cron-scheduler** | Background feed fetching                 |

### Phase 1: Core RSS Aggregator (1-2 days)

**DB Schema:**

```sql
CREATE TABLE feeds (
  id INTEGER PRIMARY KEY,
  url TEXT UNIQUE NOT NULL,
  title TEXT,
  last_fetched INTEGER
);

CREATE TABLE items (
  id INTEGER PRIMARY KEY,
  feed_id INTEGER,
  guid TEXT UNIQUE NOT NULL,
  title TEXT,
  url TEXT,
  content TEXT,
  published INTEGER,
  is_read BOOLEAN DEFAULT 0
);
```

**Fever API endpoints to implement:**

- `GET /fever/?api` - Returns groups, feeds, items
- `POST /fever/?api&mark=item&as=read&id=X` - Mark as read
- Auth via `?api_key=<hash>`

**Tasks:**

1. Set up axum server with Fever routes
2. RSS fetcher that polls feeds every 15min
3. Basic dedup (by GUID)
4. Serve items via Fever JSON format

### Phase 2: Email-to-RSS (1 day)

**Approach:** Generate unique email addresses per "feed"

```
newsletter-<uuid>@yourdomain.com
```

**Flow:**

1. User creates a newsletter "feed" → get email address
2. Forward newsletters to that address (via email forwarding rules or MX records)
3. Server receives email via SMTP → parse → store as RSS item
4. ReadKit sees it as another feed

**Email handler:**

```rust
// Parse incoming email
let parsed = mail_parser::Message::parse(&raw_email)?;

// Extract links from HTML body
let html = parsed.html_body()?;
let links = extract_links(html);  // scraper crate

// Create RSS item
let item = Item {
    title: parsed.subject(),
    content: format_links_as_html(links),
    url: links[0],  // first link as canonical
    published: parsed.date(),
    ...
};
```

### Phase 3: NixOS Module (half day)

```nix
# /etc/nixos/rss-reader.nix
{ config, pkgs, ... }:

{
  systemd.services.rss-reader = {
    description = "Custom RSS Reader";
    after = [ "network.target" ];
    wantedBy = [ "multi-user.target" ];

    serviceConfig = {
      ExecStart = "${pkgs.rss-reader}/bin/rss-reader";
      User = "rss";
      WorkingDirectory = "/data/rss";
      Restart = "always";
    };
  };

  users.users.rss = {
    isSystemUser = true;
    group = "rss";
    home = "/data/rss";
  };

  networking.firewall.allowedTCPPorts = [ 8080 ];
}
```

### Directory Structure

```
rss-reader/
├── Cargo.toml
├── src/
│   ├── main.rs
│   ├── api/
│   │   ├── fever.rs     # Fever API implementation
│   │   └── mod.rs
│   ├── db/
│   │   ├── models.rs
│   │   └── mod.rs
│   ├── fetcher/
│   │   ├── rss.rs       # RSS/Atom fetching
│   │   └── email.rs     # Email parsing
│   └── lib.rs
├── migrations/
│   └── 001_initial.sql
└── default.nix           # Nix package definition
```

### MVP Feature Checklist

**Feed Management:**

- [ ] Add RSS/Atom feed by URL
- [ ] Auto-fetch every 15min
- [ ] Dedupe by GUID

**Reading:**

- [ ] Fever API `/fever/?api` endpoint
- [ ] Mark as read/unread
- [ ] Basic auth (api_key in config)

**Newsletter:**

- [ ] Generate unique email per feed
- [ ] SMTP server (or webhook receiver)
- [ ] Parse HTML → extract links
- [ ] Store as RSS item

**NixOS:**

- [ ] systemd service
- [ ] SQLite in `/data/rss`
- [ ] Reverse proxy via Caddy (already have this)

### Quick Start Commands

```nix
# In your NixOS config
virtualisation.oci-containers.containers.rss-reader = {
  image = "ghcr.io/yourusername/rss-reader:latest";
  ports = [ "127.0.0.1:8080:8080" ];
  volumes = [ "/data/rss:/data" ];
};
```

Then point ReadKit to `https://rss.tymek.me/fever/` with your API key.

Want me to start with a basic `Cargo.toml` and skeleton code for phase 1?
