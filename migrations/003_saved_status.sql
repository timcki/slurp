ALTER TABLE items ADD COLUMN is_saved INTEGER NOT NULL DEFAULT 0 CHECK(is_saved IN (0,1));
CREATE INDEX idx_items_is_saved ON items(is_saved) WHERE is_saved = 1;
