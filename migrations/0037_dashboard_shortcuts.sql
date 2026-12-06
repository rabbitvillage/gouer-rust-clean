CREATE TABLE dashboard_shortcuts (tenant VARCHAR(48) NOT NULL, user_id BIGINT NOT NULL, body TEXT NOT NULL, updated_at BIGINT NOT NULL DEFAULT 0, PRIMARY KEY (tenant,user_id));
