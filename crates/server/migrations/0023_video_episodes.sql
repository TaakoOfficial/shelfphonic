-- Video episodes used to be left out. Forgetting what each feed last was has it read again in full.
UPDATE podcasts SET etag = NULL, last_modified = NULL;
