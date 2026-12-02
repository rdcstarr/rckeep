#!/bin/sh
# Writes api/.env for a CI run: the example, with the lines it marks as required filled in with secrets made on the spot and the address the
# test stack is reached at.
set -eu

app_key="base64:$(openssl rand -base64 32)"
server_key="$(openssl rand -base64 32)"
database_password="$(openssl rand -hex 24)"

# So the runner hides them wherever they would be printed.
echo "::add-mask::$app_key"
echo "::add-mask::$server_key"
echo "::add-mask::$database_password"

cp .env.example .env
sed -i \
    -e "s|^APP_URL=.*|APP_URL=https://localhost:8443|" \
    -e "s|^APP_KEY=.*|APP_KEY=$app_key|" \
    -e "s|^RCKEEP_SERVER_KEY=.*|RCKEEP_SERVER_KEY=$server_key|" \
    -e "s|^POSTGRES_PASSWORD=.*|POSTGRES_PASSWORD=$database_password|" \
    .env
