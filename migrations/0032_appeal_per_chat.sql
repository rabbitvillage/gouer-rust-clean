CREATE TABLE ai_appeals_v2 (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, chat_id BIGINT NOT NULL, created_at BIGINT NOT NULL, answer BIGINT NOT NULL DEFAULT 0, expires_at BIGINT NOT NULL DEFAULT 0, attempts BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,user_id,chat_id));
INSERT INTO ai_appeals_v2 (tenant,user_id,chat_id,created_at,answer,expires_at,attempts) SELECT tenant,user_id,chat_id,created_at,answer,expires_at,attempts FROM ai_appeals;
DROP TABLE ai_appeals;
ALTER TABLE ai_appeals_v2 RENAME TO ai_appeals;
