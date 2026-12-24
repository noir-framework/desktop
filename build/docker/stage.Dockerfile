# Staging an app for the desktop (build/scripts/stage-app.sh) in a container, not on the host: PHP 8.5 CLI with the
# extensions noirapi apps need to install and prebuild (Composer checks them), Composer, Node (for PRE_STAGE hooks,
# e.g. an SPA build) and rsync. build.sh runs it as the host user, with the repos at their host paths.
# Another base image, or a newer one of the same tag: a new date in the image's tag (build.sh), so every PC builds it.
#
#   docker build -t noirapi-desktop-stage:8.5-20261224 -f build/docker/stage.Dockerfile build/docker
FROM node:22-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS node
FROM composer:2@sha256:e9b7acaf51666397cca0df2e570b7e1bf01a3bb8154737244025b6e215baaa0e AS composer
FROM php:8.5-cli-bookworm@sha256:a46a30aa1caf32c10565e24aba8c311842c48befea929bfe8881f4aaa6dd056d

RUN apt-get update \
    && apt-get install -y --no-install-recommends rsync unzip git libpng-dev libjpeg-dev libfreetype6-dev libgmp-dev \
        libxml2-dev libzip-dev libicu-dev \
    && docker-php-ext-configure gd --with-jpeg --with-freetype \
    && docker-php-ext-install -j4 gd gmp soap zip intl bcmath pdo_mysql \
    && rm -rf /var/lib/apt/lists/*

COPY --from=composer /usr/bin/composer /usr/local/bin/composer
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx \
    && node --version && npm --version && composer --version && php -m > /dev/null

# PHP's own limit inside the capped container (the CLI default would be unlimited)
RUN echo 'memory_limit=2G' > /usr/local/etc/php/conf.d/zz-stage.ini
