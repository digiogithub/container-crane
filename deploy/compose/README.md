# Docker / compose install

```sh
docker compose -f deploy/compose/compose.yaml up -d
docker compose -f deploy/compose/compose.yaml logs container-crane | grep setup_token
```

Open `http://<host>:9000` and create the first administrator with the setup token
within 5 minutes (or pass `--admin-password-file` with a mounted secret).

## Swapping an existing installation (planned, milestone M2)

Stop the old container and start container-crane with the old data volume mounted at
`/data`: on first start it imports the existing `portainer.db` (ADR 0009). The old
volume is only read; to roll back, start the old image again.

## Build the image locally

```sh
docker build -t container-crane:dev .
CRANE_IMAGE=container-crane:dev docker compose -f deploy/compose/compose.yaml up -d
```
