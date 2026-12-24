-- A reader app can supply a precise EPUB location that the web reader cannot interpret.
-- Keep it on the same row so the next accepted web or KOReader update clears it atomically.
ALTER TABLE reading ADD COLUMN app_location TEXT;
