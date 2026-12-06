CREATE TABLE member_phones (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, phone VARCHAR(32) NOT NULL DEFAULT '', checked_at BIGINT NOT NULL, PRIMARY KEY (tenant,user_id));
