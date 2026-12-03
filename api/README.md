# Rckeep API

The Rckeep account service: accounts, sign-in and the encrypted items a Mac syncs. It holds ciphertext
only and cannot read what it stores. This folder is everything you need to run your own; the Mac app
connects to it through Sign in, Own server.

## What you need

- Docker with Compose v2, on a machine that stays on.
- A domain name and a TLS proxy in front of the server (step 5). The server speaks plain HTTP and the app
  accepts HTTPS with a valid certificate only.
- An SMTP account, from any provider. Sign-in codes and registration codes go out by mail, so there is no
  account service without one.

## Run it

1. Get the code and go into this folder.

   ```sh
   git clone https://github.com/rdcstarr/rckeep && cd rckeep/api
   ```

2. Copy the example settings.

   ```sh
   cp .env.example .env
   ```

3. Fill in the lines the example marks as required, and the address and the people you want.

   ```sh
   echo "APP_KEY=base64:$(openssl rand -base64 32)"
   echo "RCKEEP_SERVER_KEY=$(openssl rand -base64 32)"
   echo "POSTGRES_PASSWORD=$(openssl rand -hex 24)"
   ```

   Also set `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_PASSWORD` and `MAIL_FROM_ADDRESS` for your SMTP
   account, `APP_URL` to the https address clients will use, and `REGISTRATION_OPEN=true` or the addresses allowed to
   register in `REGISTRATION_EMAILS`: registration is closed otherwise.

   Choose that address for good. The app accepts the server at that address only: behind another name or another port
   than `APP_URL` says, it asks for the right one. What a Mac sends to prove a password or the recovery words is made for the address it
   was sent to, so that no other server can use it, and an account made at one address does not open at another. A new
   machine behind the same name changes nothing. If the name itself has to change, keep the old one pointing at the
   server; otherwise the accounts have to be made again, with the buckets and their recovery words as they are.

4. Start it.

   ```sh
   COMMIT="$(git rev-parse HEAD)" docker compose up -d --build
   curl http://127.0.0.1:8080/v1/health
   ```

   The answer is the protocol number and the commit you built. The server waits for its database, runs the
   migrations and starts. It refuses to start, with a line saying why, when `APP_KEY` or `RCKEEP_SERVER_KEY` is
   missing or malformed, when `APP_URL` is not an https address, or when the mail server is not named, does not answer
   or offers no TLS.

5. Put a TLS proxy in front of `127.0.0.1:8080`: Caddy, nginx or Traefik, with a certificate for your domain.
   With Caddy that is:

   ```
   rckeep.example.com {
       reverse_proxy 127.0.0.1:8080 {
           request_buffers 128KB
       }
   }
   ```

   Whatever the proxy, have it wait for the whole request before it passes it on, as nginx does by itself: otherwise a
   few clients that send half a request keep the server busy until it gives up on them, ten seconds later.

   Then set `TRUSTED_PROXIES=10.77.0.1` in `.env`: the gateway of the fixed network `compose.yaml` makes, which is
   where a proxy on the same machine arrives from. The limits on sign-in attempts then count each client's own
   address, taken from what the proxy appended to `X-Forwarded-For`, and not the proxy's. Name that one address and no
   wider range, and keep the port on `127.0.0.1`. Leave it empty and every client shares one address. Apply it with
   `docker compose up -d`. If `10.77.0.0/24` is taken on your machine, change the subnet in `compose.yaml` and
   this value together.

   Every program on the machine reaches the server from that same address, so each of them can name any client address it
   likes and get around those limits. On a machine that other people or programs you do not trust can use, run the proxy
   inside the stack instead, with the Caddyfile above pointing at `api:8080`. Put this in `compose.override.yaml`, set
   `TRUSTED_PROXIES=10.77.0.10`, and the server has no port on the machine at all:

   ```yaml
   services:
     api:
       ports: !reset []
     proxy:
       image: caddy:2
       restart: unless-stopped
       networks:
         default:
           ipv4_address: 10.77.0.10
       ports: ["0.0.0.0:80:80", "0.0.0.0:443:443"]
       volumes: ["./Caddyfile:/etc/caddy/Caddyfile:ro", "certificates:/data"]
   volumes:
     certificates:
   ```

   Publish no AAAA record for a server set up like this: the stack's network has no IPv6, so Docker would hand every
   IPv6 client over as one address, and they would share one client's limits.

The port is bound to the machine itself (`RCKEEP_BIND=127.0.0.1`, `RCKEEP_PORT=8080`). Change it only if the
proxy runs elsewhere, and then keep the port off the open internet.

The Compose project is named `rckeep`. A `COMPOSE_PROJECT_NAME` in your shell or in `.env` replaces that name.

## Back it up

Two things, together: the database and the two keys.

```sh
docker compose exec -T database pg_dump --username=rckeep rckeep > rckeep.sql
```

Keep `RCKEEP_SERVER_KEY` and `APP_KEY` from `.env` somewhere else than the dump. Without the server key the
stored accounts cannot be opened, and a dump kept next to it gives an attacker both halves.

To restore, on a fresh stack with the same two keys in `.env`: load the dump into the empty database, end every
session, challenge and code that was open when the dump was taken, and only then start the server, so it never
answers with them.

```sh
docker compose up -d --wait database
docker compose exec -T database psql --variable=ON_ERROR_STOP=1 --single-transaction --username=rckeep rckeep < rckeep.sql
docker compose run --rm api php artisan account:end-sessions
docker compose up -d --wait
```

Everybody signs in again with their password and a mailed code.

## Update

```sh
git pull
COMMIT="$(git rev-parse HEAD)" docker compose up -d --build
```

The migrations run when the server starts. Back up first: a migration is never undone. Set `RCKEEP_MIGRATE=false`
if you would rather run them yourself with `docker compose run --rm api php artisan migrate --force`.

Releases are also published as `ghcr.io/rdcstarr/rckeep-api:<version>` for linux/amd64 and linux/arm64: the same
image, for a setup that names `image:` in place of `build:`.

## Without a mailer

The server will not start. A code that is logged or dropped never reaches its owner, so `MAIL_MAILER` can only
be `smtp`, and the start-up check connects to the mail server to catch a wrong address, a certificate that is not
valid and a server without TLS. It does not send a message or try your password: send yourself a registration code
once everything runs.

Mail leaves over TLS or not at all. For a relay on the same machine or a private network that offers none, set
`MAIL_REQUIRE_TLS=false`.

## Sign in with Google

Optional. Without `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` the server says so and the app hides the button.

## Sign in with GitHub

Optional. Register an OAuth app in GitHub (Settings, Developer settings, OAuth Apps) with the callback
`http://127.0.0.1/callback`, then set `GITHUB_CLIENT_ID` and `GITHUB_CLIENT_SECRET`. Without them the server says so
and the app hides the button. The app asks for the `user:email` scope only, to read the primary verified address, and
the server revokes the access token as soon as it has read who the person is.

## Tests and the stand-ins

`compose.test.yaml` is for CI and for developers only. It runs the same image outside production, against a stand-in
for Google and for GitHub, and a mail catcher, behind TLS from a throwaway certificate authority, which is why `compose.yaml`
refuses to start with any token endpoint but Google's or any GitHub address but GitHub's.

## Licence

AGPL-3.0, as the rest of Rckeep (see `LICENSE` at the top of the repository). You may run it, change it and share
it. If you offer a modified version to other people as a service, you must publish your changes under the same licence.
