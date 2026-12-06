CREATE TABLE card_assets (tenant VARCHAR(48) NOT NULL,style VARCHAR(16) NOT NULL,kind VARCHAR(16) NOT NULL,body TEXT NOT NULL,updated_at BIGINT NOT NULL,PRIMARY KEY (tenant,style,kind));
