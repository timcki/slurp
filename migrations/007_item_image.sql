-- the picture a feed attaches to an entry (media:thumbnail, media:content,
-- enclosure), for entries whose content carries none.
ALTER TABLE items ADD COLUMN image_url TEXT NOT NULL DEFAULT '';
