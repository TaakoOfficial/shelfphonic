-- FB2, MOBI and AZW3 files were only known by their names. Forgetting when they were last
-- changed makes the next scan read what they say about themselves.
UPDATE media_files SET modified_ms = -1 WHERE format IN ('fb2', 'mobi', 'azw3');
