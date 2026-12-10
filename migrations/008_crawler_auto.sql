-- whether a feed's crawler setting is settled: by the user, or by slurp's
-- own check of whether the feed only publishes summaries. feeds that
-- already crawl were set by hand.
ALTER TABLE feeds ADD COLUMN crawler_decided INTEGER NOT NULL DEFAULT 0 CHECK(crawler_decided IN (0,1));
UPDATE feeds SET crawler_decided = 1 WHERE crawler = 1;

-- whether an entry's page was fetched: 0 not yet, 1 fetched, 2 tried and
-- failed. lets entries stored before their feed started crawling catch up.
ALTER TABLE items ADD COLUMN crawled INTEGER NOT NULL DEFAULT 0 CHECK(crawled IN (0,1,2));
CREATE INDEX idx_items_crawled ON items(feed_id, crawled);
