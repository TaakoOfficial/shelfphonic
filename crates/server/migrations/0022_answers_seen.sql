-- When the person who asked was shown the answer. See docs/decisions/0022-book-requests.md.
ALTER TABLE book_requests ADD COLUMN seen_at INTEGER;
-- Answers given before this aren't news.
UPDATE book_requests SET seen_at = closed_at WHERE state <> 'open';
