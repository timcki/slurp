ALTER TABLE items ADD COLUMN is_starred INTEGER NOT NULL DEFAULT 0 CHECK(is_starred IN (0,1));
CREATE INDEX idx_items_is_starred ON items(is_starred);
