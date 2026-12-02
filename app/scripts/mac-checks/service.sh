#!/usr/bin/env bash
# Runs the account service of the checked-out api/ on this runner, for real, so that the window checks can sign in to it:
# PHP, PostgreSQL, Caddy and Mailpit from Homebrew (bottles), the service's own database made on the spot with throwaway
# keys, its migrations, `php -S` on loopback, a mail catcher that the code mails go to, and Caddy in front of it with TLS
# from a throwaway authority that the System keychain trusts while the service runs. It is configured as
# api/compose.test.yaml configures the composed stack: the same variables, with the registration list naming one throwaway
# address, and the same checks as api/docker/entrypoint.sh (configuration, database, mailer, migrations) before it serves.
# Every wait has a limit, and the whole start has six minutes. What it installed and how long that took is said in the log
# and kept as facts. A service that does not come up is one failed check, service.up, with the tail of each log (the
# throwaway secrets blanked), and the window checks that need it are then not seen; this script never fails the job itself.
# Off macOS (the stub runs of these scripts, on Linux) it installs nothing, uses what is on the PATH, and trusts nothing:
# curl is given the authority instead.
# Usage: app/scripts/mac-checks/service.sh start|stop
# After start, $MC_WORK/service.env names SVC_URL (the service), SVC_MAIL_API (the catcher's API), SVC_EMAIL and
# SVC_PASSWORD (the throwaway account of this run); state `service` says `up` or `down: <why>`.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
REPO="$(cd "$HERE/../../.." && pwd)"
SVC="$MC_WORK/service"
ENV_OUT="$MC_WORK/service.env"
BUDGET=360
AUTHORITY='Rckeep checks CA'
DARWIN=no
if [ "$(uname -s)" = Darwin ]; then
	DARWIN=yes
fi
STARTED=$(date +%s)
# The stage the start is in, the log that tells most about it, and whether service.up was recorded: what the exit trap of
# start says when a command fails without a guard.
STAGE='before anything'
STAGE_LOG=''
RECORDED=no

# Says what is going on, with the seconds since the start.
say() {
	printf '[service +%ss] %s\n' "$(( $(date +%s) - STARTED ))" "$*"
}

# Prints a port that nothing listens on.
free_port() {
	local port
	while :; do
		port=$((20000 + RANDOM % 20000))
		if ! (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
			echo "$port"
			return
		fi
	done
}

# Blanks every throwaway secret of this run in the text on its standard input.
scrub() {
	# The secrets are read from their file by awk itself and replaced as plain text: base64 has + and /, and neither a
	# regular expression nor the backslashes that -v would interpret may touch them.
	SECRETS_FILE="$SVC/secrets" awk '
		BEGIN {
			file = ENVIRON["SECRETS_FILE"]
			while ((getline secret < file) > 0) if (secret != "") list[++n] = secret
		}
		{
			line = $0
			for (i = 1; i <= n; i++) {
				out = ""
				while ((at = index(line, list[i])) > 0) {
					out = out substr(line, 1, at - 1) "***"
					line = substr(line, at + length(list[i]))
				}
				line = out line
			}
			print line
		}'
}

# Copies the logs of the service, scrubbed, to the results, where the job uploads them.
save_logs() {
	local file
	mkdir -p "$MC_OUT/service"
	for file in "$SVC"/*.log; do
		[ -s "$file" ] || continue
		# shellcheck disable=SC2094 # the log of the service and its copy in the results are two files
		scrub <"$file" >"$MC_OUT/service/$(basename "$file")"
	done
}

# Runs the command $3... for at most $2 seconds with its output appended to the log $1 of the service; returns its status,
# 124 when it was stopped.
logged() {
	local name=$1 seconds=$2 status=0
	shift 2
	run_limited "$seconds" "$@" || status=$?
	cat "$LIMITED_OUT" "$LIMITED_ERR" >>"$SVC/$name.log"
	rm -f "$LIMITED_OUT" "$LIMITED_ERR"
	return "$status"
}

# Runs the command as root and ends it after $1 seconds: root's own alarm does, where a signal from this user might not.
as_root() {
	local seconds=$1
	shift
	sudo -n perl -e 'alarm shift; exec @ARGV' "$seconds" "$@"
}

# Prints the process id $1 and all that descend from it, found by parent process id, children first.
tree_of() {
	local child
	for child in $(pgrep -P "$1" 2>/dev/null || true); do
		tree_of "$child"
	done
	echo "$1"
}

# Stops everything started, takes the authority out of the trust settings, and removes the service's folder. What is left over fails service.stopped.
stop_service() {
	local name pid left='' port tree pgbin kept=''
	if [ ! -d "$SVC" ]; then
		return 0
	fi
	save_logs
	# The last started goes first.
	if [ -f "$SVC/pids" ]; then
		while read -r name pid; do
			if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
				# PHP's server keeps workers of its own: the whole tree goes.
				tree=$(tree_of "$pid" | tr '\n' ' ')
				# shellcheck disable=SC2086
				kill $tree 2>/dev/null || true
				wait_while 10 kill -0 "$pid"
				if kill -0 "$pid" 2>/dev/null; then
					# shellcheck disable=SC2086
					kill -KILL $tree 2>/dev/null || true
					left="$left $name"
				fi
			fi
		done < <(sed '1!G;h;$!d' "$SVC/pids")
	fi
	pgbin=$(cat "$SVC/pgbin" 2>/dev/null || true)
	if [ -d "$SVC/pg" ] && [ -n "$pgbin" ]; then
		"$pgbin/pg_ctl" -D "$SVC/pg" stop -m immediate -w -t 30 >>"$SVC/pg.log" 2>&1 || true
	fi
	if [ -f "$SVC/ports" ]; then
		while read -r name port; do
			if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
				left="$left $name"
			fi
		done <"$SVC/ports"
	fi
	if [ "$DARWIN" = yes ]; then
		if [ -f "$SVC/trust-added" ]; then
			as_root 15 security delete-certificate -t -Z "$(cat "$SVC/trust-added")" /Library/Keychains/System.keychain >/dev/null 2>&1 </dev/null || true
			if as_root 15 security find-certificate -Z -c "$AUTHORITY" /Library/Keychains/System.keychain >/dev/null 2>&1 </dev/null; then
				# Not a failure: macOS may want a person for it, the key is deleted below, and the runner is thrown away.
				kept=' (macOS kept the certificate of the authority, whose key is gone)'
			fi
		fi
	fi
	rm -rf "$SVC"
	rm -f "$ENV_OUT"
	case $(state_get service) in
		down:*) ;;
		*) state_set service stopped ;;
	esac
	if [ -z "$left" ]; then
		record service.stopped passed "the service, its database, the catcher, the proxy and the authority are gone$kept"
	else
		record service.stopped failed "left over after stop:$left"
	fi
}

# Ends the start with the check service.up failed, saying why ($1) and the end of the log named by $2 (its file name without
# .log), keeping every log in the results, and cleans up. The state stays "down: <why>" for the checks that need the service.
fail_start() {
	local detail="$1" last=''
	if [ -n "${2:-}" ] && [ -s "$SVC/$2.log" ]; then
		last=$(tail -n 3 "$SVC/$2.log" | scrub | tr '\n' ' ' | cut -c1-240)
		detail="$detail (the end of $2.log: $last)"
	fi
	save_logs
	record service.up failed "$detail; all the logs are in the artifact, folder service"
	RECORDED=yes
	stop_service
	state_set service "down: $1"
	exit 0
}

# Names the stage $1 the start has reached and, when it has one, the log $2 (its file name without .log) that tells most about it.
stage() {
	STAGE=$1
	STAGE_LOG=${2:-}
}

# The exit trap of start: a command that failed without a guard (set -e), or a signal such as the end of the step's time,
# ends the start as a guarded failure does: service.up failed with the stage, the logs kept and everything stopped.
# An unbound variable ends bash 3.2 with status 0, so what was recorded decides, and not the status.
on_start_exit() {
	local status=$?
	trap - EXIT
	if [ "$RECORDED" != yes ]; then
		fail_start "the start stopped at '$STAGE' (status $status)" "$STAGE_LOG"
	fi
}

# Fails the start when it has run out of its six minutes.
within_budget() {
	if [ $(( $(date +%s) - STARTED )) -gt "$BUDGET" ]; then
		fail_start "the start took more than $((BUDGET / 60)) minutes, at: $1"
	fi
}

# Installs what the service needs from Homebrew and says what it installed and how long that took; off macOS, only checks that
# it is there.
install_tools() {
	local began tool modules
	began=$(date +%s)
	if [ "$DARWIN" = yes ]; then
		say 'installing php@8.5, composer, postgresql@18, caddy and mailpit from Homebrew'
		HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ENV_HINTS=1 \
			logged brew 270 brew install php@8.5 composer postgresql@18 caddy mailpit || fail_start "brew install did not finish (status $?)" brew
		say "installed: $(brew list --versions php@8.5 composer postgresql@18 caddy mailpit | tr '\n' ',') in $(( $(date +%s) - began )) s"
		# The PHP of production, before the newer one that Homebrew's composer brings along.
		PATH="$(brew --prefix php@8.5)/bin:$PATH"
		PGBIN="$(brew --prefix postgresql@18)/bin"
	else
		PGBIN=$(dirname "$(command -v initdb 2>/dev/null || find /usr/lib/postgresql -name initdb 2>/dev/null | tail -n 1)")
	fi
	for tool in php composer caddy mailpit; do
		command -v "$tool" >/dev/null 2>&1 || fail_start "$tool is not installed"
	done
	[ -x "$PGBIN/initdb" ] || fail_start "initdb is not installed"
	printf '%s' "$PGBIN" >"$SVC/pgbin"
	php -r 'exit(intdiv(PHP_VERSION_ID, 100) === 805 ? 0 : 1);' || fail_start "php is $(php -r 'echo PHP_VERSION;'), and the service needs 8.5"
	modules=$(php -m)
	for tool in pdo_pgsql intl mbstring; do
		printf '%s\n' "$modules" | grep -qix "$tool" || fail_start "php has no $tool extension"
	done
	fact service_tools "php $(php -r 'echo PHP_VERSION;'), $(php "$(command -v composer)" --version --no-ansi 2>/dev/null | head -n 1), $("$PGBIN/postgres" --version), $(caddy version | head -n 1), mailpit $(mailpit version 2>/dev/null | head -n 1)"
	fact service_install_seconds "$(( $(date +%s) - began ))"
}

# Makes the throwaway secrets and the throwaway account of this run, and keeps the secrets in a file to blank them in logs.
make_secrets() {
	APP_KEY="base64:$(openssl rand -base64 32)"
	SERVER_KEY=$(openssl rand -base64 32)
	DB_PASSWORD=$(openssl rand -hex 24)
	SVC_EMAIL="mc-$(openssl rand -hex 4)@example.test"
	SVC_PASSWORD=$(openssl rand -hex 12)
	printf '%s\n%s\n%s\n%s\n' "$APP_KEY" "$SERVER_KEY" "$DB_PASSWORD" "$SVC_PASSWORD" >"$SVC/secrets"
}

# Copies api/ without what the service does not run, and installs its PHP packages as the image does (api/Dockerfile).
prepare_api() {
	mkdir -p "$SVC/api"
	(cd "$REPO/api" && tar -cf - --exclude=./vendor --exclude=./tests --exclude=./.env --exclude=./storage/logs .) |
		(cd "$SVC/api" && tar -xf -)
	mkdir -p "$SVC/api/storage/app" "$SVC/api/storage/framework/cache" "$SVC/api/storage/framework/sessions" \
		"$SVC/api/storage/framework/views" "$SVC/api/storage/logs" "$SVC/api/bootstrap/cache"
	say 'composer install --no-dev with the api lock'
	export COMPOSER_HOME="$SVC/composer" COMPOSER_NO_INTERACTION=1
	logged composer 180 php "$(command -v composer)" install --working-dir="$SVC/api" --no-dev --no-interaction --no-progress --no-scripts --prefer-dist ||
		fail_start "composer install did not finish (status $?)" composer
	logged composer 60 php "$(command -v composer)" dump-autoload --working-dir="$SVC/api" --no-dev --no-interaction --no-scripts --classmap-authoritative ||
		fail_start "composer dump-autoload failed" composer
}

# Writes the configuration of the service as api/compose.test.yaml gives it, outside production, with the mail going to the
# catcher and the registration list naming the throwaway address.
write_config() {
	umask 077
	cat >"$SVC/api/.env" <<ENV
APP_NAME=Rckeep
APP_ENV=testing
APP_DEBUG=false
APP_URL=https://localhost:$TLS_PORT
APP_KEY=$APP_KEY
RCKEEP_SERVER_KEY=$SERVER_KEY
REGISTRATION_OPEN=false
REGISTRATION_EMAILS=$SVC_EMAIL
DB_CONNECTION=pgsql
DB_HOST=127.0.0.1
DB_PORT=$PG_PORT
DB_DATABASE=rckeep
DB_USERNAME=rckeep
DB_PASSWORD=$DB_PASSWORD
LOG_CHANNEL=stderr
MAIL_MAILER=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=$SMTP_PORT
MAIL_REQUIRE_TLS=false
MAIL_FROM_ADDRESS=noreply@example.test
MAIL_REPLY_TO_ADDRESS=noreply@example.test
MAIL_EHLO_DOMAIN=localhost
GOOGLE_CLIENT_ID=
GOOGLE_CLIENT_SECRET=
GOOGLE_TOKEN_URL=
ENV
	umask 022
}

# Starts the command $2... in the background, its output in the log $1, and keeps its name and process id.
launch() {
	local name=$1
	shift
	nohup "$@" >"$SVC/$name.log" 2>&1 </dev/null &
	printf '%s %s\n' "$name" "$!" >>"$SVC/pids"
}

# Waits up to $2 seconds for the URL $1 to answer; $3... are further arguments of curl.
wait_url() {
	local url=$1 seconds=$2 ticks=0
	shift 2
	while [ "$ticks" -lt "$seconds" ]; do
		if curl -fsS --max-time 5 "$@" "$url" >/dev/null 2>&1; then
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	return 1
}

# Starts the mail catcher: SMTP on loopback for the service, its API for the checks.
start_mailpit() {
	say "mail catcher: SMTP 127.0.0.1:$SMTP_PORT, API 127.0.0.1:$MAIL_PORT"
	launch mailpit mailpit --listen "127.0.0.1:$MAIL_PORT" --smtp "127.0.0.1:$SMTP_PORT"
	wait_url "http://127.0.0.1:$MAIL_PORT/api/v1/info" 30 || fail_start 'the mail catcher did not answer' mailpit
}

# Makes the service's own PostgreSQL cluster, starts it on loopback, and makes the database.
start_postgres() {
	say "PostgreSQL on 127.0.0.1:$PG_PORT"
	printf '%s\n' "$DB_PASSWORD" >"$SVC/pgpass"
	logged pg 60 "$PGBIN/initdb" -D "$SVC/pg" -U rckeep --auth=scram-sha-256 --pwfile="$SVC/pgpass" -E UTF8 --locale=C ||
		fail_start 'initdb failed' pg
	rm -f "$SVC/pgpass"
	logged pg 90 "$PGBIN/pg_ctl" -D "$SVC/pg" -o "-p $PG_PORT -c listen_addresses=127.0.0.1 -c unix_socket_directories=$SVC" \
		-l "$SVC/pg-server.log" -w -t 60 start || fail_start 'PostgreSQL did not start' pg-server
	PGPASSWORD=$DB_PASSWORD logged pg 30 "$PGBIN/createdb" -h 127.0.0.1 -p "$PG_PORT" -U rckeep rckeep || fail_start 'the database could not be made' pg
}

# Runs the checks of api/docker/entrypoint.sh, then the migrations.
check_and_migrate() {
	local check
	for check in config database mailer; do
		logged check 120 php "$SVC/api/docker/check.php" "$check" || fail_start "the service's own check of its $check failed" check
	done
	logged migrate 120 php "$SVC/api/docker/migrate.php" || fail_start 'the migrations failed' migrate
}

# Starts the service on loopback, plain HTTP: the proxy in front of it is what speaks TLS.
start_api() {
	say "the service on 127.0.0.1:$API_PORT"
	(
		cd "$SVC/api"
		# The server's workers are forks, and on macOS libpq's Kerberos probe dies in a fork.
		PGGSSENCMODE=disable OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES PHP_CLI_SERVER_WORKERS=4 launch api php -S "127.0.0.1:$API_PORT" -t public public/index.php
	)
	wait_url "http://127.0.0.1:$API_PORT/v1/health" 30 || fail_start 'the service did not answer its health on loopback' api
	# Health asks the database nothing: this does, through the same workers the app's requests reach.
	curl -fsS --max-time 10 -A 'Rckeep/9.9.9' -H 'Content-Type: application/json' -H 'Accept: application/json' \
		-d '{"email":"probe@example.test"}' "http://127.0.0.1:$API_PORT/v1/auth/params" >/dev/null 2>>"$SVC/api.log" ||
		fail_start 'the service answers its health and fails as soon as it needs the database' api
}

# Makes a throwaway authority and a certificate for localhost that it signs, with openssl and its configuration files only
# (LibreSSL, which macOS ships, has no -addext).
make_pki() {
	local dir="$SVC/tls"
	mkdir -p "$dir"
	cat >"$dir/ca.cnf" <<CNF
[req]
distinguished_name = dn
prompt = no
x509_extensions = v3_ca
[dn]
CN = $AUTHORITY
[v3_ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign
subjectKeyIdentifier = hash
CNF
	printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\nkeyUsage=critical,digitalSignature\n' >"$dir/leaf.ext"
	if ! {
		logged tls 30 openssl ecparam -name prime256v1 -genkey -noout -out "$dir/ca.key" &&
			logged tls 30 openssl req -new -x509 -key "$dir/ca.key" -days 7 -config "$dir/ca.cnf" -out "$dir/ca.pem" &&
			logged tls 30 openssl ecparam -name prime256v1 -genkey -noout -out "$dir/leaf.key" &&
			logged tls 30 openssl req -new -key "$dir/leaf.key" -subj /CN=localhost -out "$dir/leaf.csr" &&
			logged tls 30 openssl x509 -req -in "$dir/leaf.csr" -CA "$dir/ca.pem" -CAkey "$dir/ca.key" -CAcreateserial -days 7 \
				-extfile "$dir/leaf.ext" -out "$dir/leaf.pem"
	}; then
		fail_start 'the certificates could not be made with openssl' tls
	fi
	chmod 644 "$dir/leaf.pem" "$dir/ca.pem"
}

# Makes the System keychain trust the authority as root, which macOS does without a dialog. Only on macOS.
trust_authority() {
	local sha
	if [ "$DARWIN" != yes ]; then
		return 0
	fi
	say 'trusting the throwaway authority in the System keychain'
	logged trust 20 sudo -n true || fail_start 'sudo asks for a password on this runner'
	sha=$(openssl x509 -in "$SVC/tls/ca.pem" -noout -fingerprint -sha1 | cut -d= -f2 | tr -d ':')
	# Written first: add-trusted-cert puts the certificate in the keychain before it sets the trust, and stop then always looks.
	printf '%s' "$sha" >"$SVC/trust-added"
	logged trust 60 as_root 45 security add-trusted-cert -d -r trustRoot -p ssl -k /Library/Keychains/System.keychain "$SVC/tls/ca.pem" ||
		fail_start "the authority could not be added to the System keychain (status $?)" trust
}

# Starts Caddy on loopback with the certificate: TLS in front of the service, nothing else configured.
start_caddy() {
	say "TLS on 127.0.0.1:$TLS_PORT"
	cat >"$SVC/Caddyfile" <<CADDY
{
	admin off
	auto_https off
}

127.0.0.1:$TLS_PORT, localhost:$TLS_PORT {
	bind 127.0.0.1
	tls $SVC/tls/leaf.pem $SVC/tls/leaf.key
	reverse_proxy 127.0.0.1:$API_PORT
}
CADDY
	logged caddy 30 caddy validate --config "$SVC/Caddyfile" --adapter caddyfile || fail_start 'the Caddyfile does not validate' caddy
	XDG_DATA_HOME="$SVC/caddy-data" XDG_CONFIG_HOME="$SVC/caddy-config" launch caddy caddy run --config "$SVC/Caddyfile" --adapter caddyfile
}

# Asks the service's health over TLS with the system's trust on macOS, which is what the app will have, and with the
# authority given to curl elsewhere. No window is driven before this answers.
wait_tls_health() {
	local ticks=0 url="https://localhost:$TLS_PORT/v1/health" curl_bin=curl
	if [ "$DARWIN" = yes ]; then
		curl_bin=/usr/bin/curl
	fi
	while [ "$ticks" -lt 45 ]; do
		if [ "$DARWIN" = yes ]; then
			"$curl_bin" -fsS --max-time 5 "$url" >/dev/null 2>>"$SVC/health.log" && return 0
		else
			"$curl_bin" -fsS --max-time 5 --cacert "$SVC/tls/ca.pem" "$url" >/dev/null 2>>"$SVC/health.log" && return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	return 1
}

# Starts everything and records the outcome.
start_service() {
	if [ -d "$SVC" ]; then
		stop_service
	fi
	stage 'making the folder and choosing the ports'
	umask 077
	mkdir -p "$SVC"
	umask 022
	PG_PORT=$(free_port)
	SMTP_PORT=$(free_port)
	MAIL_PORT=$(free_port)
	API_PORT=$(free_port)
	TLS_PORT=$(free_port)
	printf 'postgres %s\nsmtp %s\nmail %s\napi %s\ntls %s\n' "$PG_PORT" "$SMTP_PORT" "$MAIL_PORT" "$API_PORT" "$TLS_PORT" >"$SVC/ports"
	state_set service starting
	stage 'making the secrets'
	make_secrets
	stage 'installing the tools' brew
	install_tools
	within_budget 'the tools'
	stage 'copying api/ and installing its packages' composer
	prepare_api
	within_budget 'composer'
	stage 'writing the configuration'
	write_config
	stage 'starting the mail catcher' mailpit
	start_mailpit
	stage 'starting PostgreSQL' pg
	start_postgres
	stage 'checking and migrating' migrate
	check_and_migrate
	within_budget 'the migrations'
	stage 'starting the service' api
	start_api
	stage 'making the certificates' tls
	make_pki
	stage 'trusting the authority' trust
	trust_authority
	stage 'starting TLS in front' caddy
	start_caddy
	stage 'waiting for the health over TLS' health
	wait_tls_health || fail_start "the service's health did not answer over TLS with the system's trust" health
	within_budget 'the health check'
	printf 'SVC_URL=https://localhost:%s\nSVC_MAIL_API=http://127.0.0.1:%s\nSVC_EMAIL=%s\nSVC_PASSWORD=%s\n' \
		"$TLS_PORT" "$MAIL_PORT" "$SVC_EMAIL" "$SVC_PASSWORD" >"$ENV_OUT"
	chmod 600 "$ENV_OUT"
	stage 'recording the start'
	state_set service up
	RECORDED=yes
	record service.up passed "the account service of this checkout answers its health over TLS on https://localhost:$TLS_PORT with the throwaway authority trusted by the system, started in $(( $(date +%s) - STARTED )) s; mail goes to a catcher on loopback and one throwaway address may register"
}

case ${1:-} in
	start)
		trap on_start_exit EXIT
		trap 'exit 143' TERM
		trap 'exit 130' INT
		start_service
		;;
	stop) stop_service ;;
	*)
		echo "usage: service.sh start|stop" >&2
		exit 1
		;;
esac
