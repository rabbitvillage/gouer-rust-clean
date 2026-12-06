CREATE INDEX IF NOT EXISTS message_chat_time ON message_history (tenant,chat_id,sent_at);
CREATE TABLE member_events (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, cycle VARCHAR(32) NOT NULL, kind VARCHAR(8) NOT NULL, at BIGINT NOT NULL, inviter BIGINT NOT NULL DEFAULT 0, counted BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,chat_id,user_id,cycle,kind));
CREATE INDEX IF NOT EXISTS member_event_time ON member_events (tenant,chat_id,at);
CREATE TABLE invite_links (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, link VARCHAR(200) NOT NULL, created_at BIGINT NOT NULL, expires_at BIGINT NOT NULL, member_limit BIGINT NOT NULL, PRIMARY KEY (tenant,chat_id,user_id));
CREATE INDEX IF NOT EXISTS invite_link_url ON invite_links (tenant,chat_id,link);
