# The Rckeep account server: one FrankenPHP process serving the API over plain HTTP on port 8080. TLS is the proxy in front of it.
#
#   docker build --build-arg COMMIT="$(git rev-parse HEAD)" -t rckeep-api api/
#
# Nothing secret is in the image: the keys, the database and the mailer come from the environment when it starts.

# FrankenPHP 1.14.0 on PHP 8.5.13, Debian 13.
FROM dunglas/frankenphp:1.14.0-php8.5.13-trixie@sha256:b8e0919047838ea32771ef573d74df9a9128de1e908a999366e26c11bc6e7ba4 AS base

# The image's own FrankenPHP carries a file capability for ports below 1024, which a container without capabilities cannot exec.
RUN install-php-extensions pdo_pgsql intl \
    && setcap -r /usr/local/bin/frankenphp \
    && mv "$PHP_INI_DIR/php.ini-production" "$PHP_INI_DIR/php.ini"
# A checkout made under umask 077 holds files only their owner can read, and the server runs as someone else.
COPY docker/php.ini "$PHP_INI_DIR/conf.d/zz-rckeep.ini"
RUN chmod u=rw,go=r "$PHP_INI_DIR/conf.d/zz-rckeep.ini"


FROM base AS vendor

COPY --from=composer:2.11.3@sha256:5b2137f112f939a92788ceb5e55f54859d9dbf467a44037cf7760bdda949f365 /usr/bin/composer /usr/bin/composer
RUN install-php-extensions zip

WORKDIR /app
COPY composer.json composer.lock ./
RUN composer install --no-dev --no-interaction --no-progress --no-scripts --no-autoloader --prefer-dist

COPY app app
COPY database database
RUN composer dump-autoload --no-dev --no-interaction --no-scripts --classmap-authoritative \
    && chmod -R u=rwX,go=rX /app


FROM base AS final

# The commit this image was built from, which `health` reports. Empty is allowed and health then says null.
ARG COMMIT=
ARG VERSION=

# Replaces every label the base image carries, which describe FrankenPHP.
LABEL org.opencontainers.image.title="Rckeep API" \
      org.opencontainers.image.description="The Rckeep account service: accounts and encrypted items, nothing it can read." \
      org.opencontainers.image.url="https://github.com/rdcstarr/rckeep" \
      org.opencontainers.image.source="https://github.com/rdcstarr/rckeep" \
      org.opencontainers.image.vendor="rdcstarr" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$COMMIT"

RUN groupadd --gid 10001 rckeep \
    && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin rckeep

WORKDIR /app
COPY . .
# Before the vendor tree is copied in, which the vendor stage already made readable: the change then costs no second copy of it.
RUN chmod -R u=rwX,go=rX /app
COPY --from=vendor /app/vendor vendor

# Only storage/ and bootstrap/cache are writable by the server; everything else belongs to root.
RUN mkdir -p storage/app storage/framework/cache storage/framework/sessions storage/framework/views storage/logs bootstrap/cache \
    && chown -R rckeep:rckeep storage bootstrap/cache \
    && chmod +x docker/entrypoint.sh \
    && if [ -n "$COMMIT" ]; then \
        printf '%s' "$COMMIT" | grep -Eq '^[0-9a-f]{7,64}$' || { echo "COMMIT must be a hexadecimal commit id" >&2; exit 1; }; \
        printf '%s\n' "$COMMIT" > COMMIT; \
    fi

ENV APP_ENV=production \
    APP_DEBUG=false \
    LOG_CHANNEL=stderr \
    XDG_DATA_HOME=/tmp/caddy/data \
    XDG_CONFIG_HOME=/tmp/caddy/config

USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=120s --retries=3 \
    CMD curl --fail --silent --output /dev/null http://127.0.0.1:8080/v1/health || exit 1

ENTRYPOINT ["/app/docker/entrypoint.sh"]
CMD ["frankenphp", "run", "--config", "/app/docker/Caddyfile", "--adapter", "caddyfile"]
