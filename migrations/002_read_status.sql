ALTER TABLE items ADD COLUMN is_read INTEGER NOT NULL DEFAULT 0 CHECK(is_read IN (0,1));
CREATE INDEX idx_items_is_read ON items(is_read);
