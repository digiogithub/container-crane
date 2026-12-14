-- Management configuration of a registry (`POST /api/registries/{id}/configure`): the
-- credentials and TLS material used to browse it, as one encrypted JSON secret.
ALTER TABLE registries ADD COLUMN management_secret INTEGER REFERENCES secrets(id) ON DELETE SET NULL;
