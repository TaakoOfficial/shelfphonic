-- Highlights in PDFs, and changes made without a connection. See
-- docs/decisions/0034-annotations.md.
-- A PDF page holds any number of highlights, and still only one bookmark.
DROP INDEX annotations_one_bookmark_a_page;
CREATE UNIQUE INDEX annotations_one_bookmark_a_page ON annotations (user_id, edition_id, page)
    WHERE page IS NOT NULL AND kind = 'bookmark';
-- What was removed, so that a request to make it which arrives late doesn't bring it back.
CREATE TABLE annotation_removals (
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    id         TEXT COLLATE "C" NOT NULL,
    removed_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE TABLE bookmark_removals (
    user_id    TEXT COLLATE "C" NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    edition_id TEXT COLLATE "C" NOT NULL REFERENCES editions (id) ON DELETE CASCADE,
    seconds    BIGINT NOT NULL,
    removed_at BIGINT NOT NULL,
    PRIMARY KEY (user_id, edition_id, seconds)
);
CREATE INDEX bookmark_removals_by_edition ON bookmark_removals (edition_id);
