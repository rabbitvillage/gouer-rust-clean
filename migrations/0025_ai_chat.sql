CREATE TABLE ai_chat_turns (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, message_id BIGINT NOT NULL, role VARCHAR(12) NOT NULL, user_id BIGINT NOT NULL, reply_to BIGINT NOT NULL DEFAULT 0, content TEXT NOT NULL, at BIGINT NOT NULL, PRIMARY KEY (tenant,chat_id,message_id,role));
CREATE INDEX IF NOT EXISTS ai_chat_user_time ON ai_chat_turns (tenant,chat_id,user_id,at);
CREATE INDEX IF NOT EXISTS ai_chat_chat_time ON ai_chat_turns (tenant,chat_id,at);
CREATE INDEX IF NOT EXISTS ai_chat_tenant_time ON ai_chat_turns (tenant,at);
CREATE TABLE ai_fortunes (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, day VARCHAR(10) NOT NULL, chat_id BIGINT NOT NULL, state VARCHAR(8) NOT NULL, body TEXT NOT NULL, at BIGINT NOT NULL, PRIMARY KEY (tenant,user_id,day));
