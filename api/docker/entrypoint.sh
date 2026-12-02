#!/bin/sh
# Starts the API container: refuses a configuration that cannot work, waits for the database, migrates, then hands over to the web server.
set -eu

refuse() {
    echo "rckeep: refusing to start: $*" >&2
    exit 1
}

[ -n "${RCKEEP_SERVER_KEY:-}" ] || refuse "RCKEEP_SERVER_KEY is empty. Make one with: openssl rand -base64 32 (keep it outside the database and its backups)."
[ -n "${APP_KEY:-}" ] || refuse "APP_KEY is empty. Make one with: echo \"base64:\$(openssl rand -base64 32)\""
# Laravel's AES-256 key: the prefix, then 32 random bytes in base64.
case "$APP_KEY" in
    base64:*) [ "$(printf '%s' "${APP_KEY#base64:}" | base64 -d 2>/dev/null | wc -c)" -eq 32 ] ;;
    *) false ;;
esac || refuse "APP_KEY is not base64: followed by 32 random bytes in base64. Make one with: echo \"base64:\$(openssl rand -base64 32)\""
[ "${MAIL_MAILER:-smtp}" = smtp ] || refuse "MAIL_MAILER is '${MAIL_MAILER}', and only smtp is accepted: a code that is logged or dropped never reaches its owner."
[ -n "${MAIL_HOST:-}" ] || refuse "MAIL_HOST is empty. Nobody can register or sign in without the mailed code; name an SMTP server."
[ -n "${MAIL_FROM_ADDRESS:-}" ] || refuse "MAIL_FROM_ADDRESS is empty. Name the address your SMTP provider lets you send from."

# The writable folders may be empty tmpfs mounts.
mkdir -p storage/app storage/framework/cache storage/framework/sessions storage/framework/views storage/logs bootstrap/cache

# Booting the application is what checks the server key, the mailer and the token endpoint, and the check prints
# the reason as one line whatever the log settings are.
php docker/check.php config || refuse "the application rejected its configuration (the line above says why)."
php artisan config:cache --no-ansi >/dev/null || refuse "the configuration could not be cached."

php docker/check.php database || refuse "the database did not answer (see the line above)."
php docker/check.php mailer || refuse "the mail server cannot be used (the line above says why)."

if [ "${RCKEEP_MIGRATE:-true}" != false ]; then
    php docker/migrate.php
fi

exec "$@"
