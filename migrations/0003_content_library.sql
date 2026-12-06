CREATE TABLE content_library (tenant VARCHAR(48) NOT NULL, id VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, owner_id BIGINT NOT NULL, kind VARCHAR(16) NOT NULL, body TEXT NOT NULL, revision BIGINT NOT NULL DEFAULT 1, state VARCHAR(24) NOT NULL DEFAULT 'draft', created_at BIGINT NOT NULL, updated_at BIGINT NOT NULL, next_due_at BIGINT NOT NULL DEFAULT 0, last_run_at BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,id));
CREATE INDEX content_library_list ON content_library (tenant,kind,chat_id,owner_id,state,created_at);
CREATE INDEX content_library_due ON content_library (tenant,kind,state,next_due_at);
ALTER TABLE jobs ADD COLUMN result TEXT NOT NULL DEFAULT 'null';
