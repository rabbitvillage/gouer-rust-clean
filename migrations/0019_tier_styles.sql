ALTER TABLE card_tiers ADD COLUMN style VARCHAR(16) NOT NULL DEFAULT '';
UPDATE card_tiers SET style='blackgold' WHERE tier_key='vip' OR UPPER(name)='VIP';
