CREATE TABLE emoji_reaction_counts (tenant VARCHAR(48) NOT NULL, chat_id BIGINT NOT NULL, user_id BIGINT NOT NULL, day BIGINT NOT NULL, reactions BIGINT NOT NULL DEFAULT 0, last_update BIGINT NOT NULL DEFAULT -1, updated_at BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,chat_id,user_id,day));
CREATE INDEX IF NOT EXISTS emoji_reaction_counts_day ON emoji_reaction_counts (tenant,day,chat_id);
