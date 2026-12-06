CREATE TABLE IF NOT EXISTS flood_queue (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, cycle VARCHAR(64) NOT NULL, seq BIGINT NOT NULL, kind VARCHAR(16) NOT NULL, user_chat BIGINT NOT NULL DEFAULT 0, user_body TEXT NOT NULL, arrived_at BIGINT NOT NULL, state VARCHAR(16) NOT NULL DEFAULT 'waiting', reachable BIGINT NOT NULL DEFAULT 0, contacted_at BIGINT NOT NULL DEFAULT 0, activated_at BIGINT NOT NULL DEFAULT 0, noticed_at BIGINT NOT NULL DEFAULT 0, nonce VARCHAR(32) NOT NULL DEFAULT '', helper BIGINT NOT NULL DEFAULT 0, ended_at BIGINT NOT NULL DEFAULT 0, reason VARCHAR(32) NOT NULL DEFAULT '', PRIMARY KEY (tenant,chat_id,user_id,cycle));
CREATE INDEX IF NOT EXISTS flood_queue_state ON flood_queue (tenant,state,chat_id,seq);
ALTER TABLE inbox ADD COLUMN lane BIGINT NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS inbox_lane ON inbox (tenant,state,lane,update_id);
ALTER TABLE jobs ADD COLUMN priority BIGINT NOT NULL DEFAULT 1;
CREATE INDEX IF NOT EXISTS jobs_priority ON jobs (tenant,state,priority,due_at);
