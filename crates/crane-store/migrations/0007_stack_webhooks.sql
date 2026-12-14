-- Webhook UUIDs are looked up on every call and must be unique.
CREATE UNIQUE INDEX stacks_webhook ON stacks(webhook) WHERE webhook IS NOT NULL;
