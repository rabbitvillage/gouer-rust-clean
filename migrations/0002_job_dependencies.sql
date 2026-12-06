ALTER TABLE jobs ADD COLUMN depends_on VARCHAR(128) NOT NULL DEFAULT '';
CREATE TABLE IF NOT EXISTS message_history (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, message_id BIGINT NOT NULL, sent_at BIGINT NOT NULL, accepted BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,chat_id,message_id));
CREATE INDEX IF NOT EXISTS message_user_time ON message_history (tenant,chat_id,user_id,sent_at);
CREATE TABLE IF NOT EXISTS reaction_tests (id VARCHAR(48) PRIMARY KEY, tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, body TEXT NOT NULL, state VARCHAR(24) NOT NULL, started_at BIGINT NOT NULL, closes_at BIGINT NOT NULL);
CREATE TABLE IF NOT EXISTS reaction_answers (test_id VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, elapsed_ms BIGINT NOT NULL, correct BIGINT NOT NULL, PRIMARY KEY(test_id,user_id));
