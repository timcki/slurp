ALTER TABLE items ADD COLUMN changed_at INTEGER NOT NULL DEFAULT 0;
UPDATE items SET changed_at = created_at;
CREATE INDEX idx_items_changed_at ON items(changed_at);
