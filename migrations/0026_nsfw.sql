CREATE TABLE nsfw_verdicts (tenant VARCHAR(48) NOT NULL, file_unique_id VARCHAR(128) NOT NULL, score BIGINT NOT NULL, label VARCHAR(16) NOT NULL DEFAULT '', model VARCHAR(64) NOT NULL DEFAULT '', checked_at BIGINT NOT NULL, PRIMARY KEY (tenant,file_unique_id));
CREATE INDEX IF NOT EXISTS nsfw_verdicts_age ON nsfw_verdicts (tenant,checked_at);
CREATE TABLE nsfw_usage (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, day BIGINT NOT NULL, checks BIGINT NOT NULL DEFAULT 0, blocked BIGINT NOT NULL DEFAULT 0, skipped BIGINT NOT NULL DEFAULT 0, failed BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,chat_id,day));
CREATE INDEX IF NOT EXISTS nsfw_usage_day ON nsfw_usage (tenant,day);
