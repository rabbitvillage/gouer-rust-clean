CREATE TABLE moderation_log (tenant VARCHAR(48) NOT NULL, id VARCHAR(160) NOT NULL, chat_id BIGINT NOT NULL, actor BIGINT NOT NULL DEFAULT 0, target BIGINT NOT NULL, action VARCHAR(16) NOT NULL, detail TEXT NOT NULL, created_at BIGINT NOT NULL, PRIMARY KEY (tenant,id));
CREATE INDEX IF NOT EXISTS moderation_log_chat_time ON moderation_log (tenant,chat_id,created_at);
CREATE INDEX IF NOT EXISTS moderation_log_age ON moderation_log (tenant,created_at);
CREATE TABLE moderators (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, added_by BIGINT NOT NULL DEFAULT 0, created_at BIGINT NOT NULL, PRIMARY KEY (tenant,chat_id,user_id));
