CREATE TABLE warnings (tenant VARCHAR(48) NOT NULL,chat_id BIGINT NOT NULL,user_id BIGINT NOT NULL,count BIGINT NOT NULL DEFAULT 0,updated_at BIGINT NOT NULL,PRIMARY KEY (tenant,chat_id,user_id));
