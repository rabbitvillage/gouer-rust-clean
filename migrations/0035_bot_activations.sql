CREATE TABLE bot_activations (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, role VARCHAR(16) NOT NULL, first_at BIGINT NOT NULL DEFAULT 0, last_at BIGINT NOT NULL DEFAULT 0, reachable BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,chat_id,user_id,role));
CREATE INDEX IF NOT EXISTS bot_activations_user ON bot_activations (tenant,user_id);
INSERT INTO bot_activations (tenant,chat_id,user_id,role,first_at,last_at,reachable) SELECT tenant,chat_id,owner_id,'creator',0,0,0 FROM chats WHERE owner_id>0;
