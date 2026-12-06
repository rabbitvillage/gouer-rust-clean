CREATE TABLE group_tags (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, tag_id BIGINT NOT NULL, name VARCHAR(64) NOT NULL, created_at BIGINT NOT NULL, PRIMARY KEY (tenant,user_id,tag_id));
CREATE TABLE group_tag_chats (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, tag_id BIGINT NOT NULL, chat_id BIGINT NOT NULL, PRIMARY KEY (tenant,user_id,tag_id,chat_id));
CREATE INDEX IF NOT EXISTS group_tag_chat ON group_tag_chats (tenant,user_id,chat_id);
