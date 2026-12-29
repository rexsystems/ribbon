# Ribbon Wings image. Run with the Docker socket and the node's directories mounted:
#   -v /var/run/docker.sock:/var/run/docker.sock -v /etc/ribbon-wings:/etc/ribbon-wings
#   -v /var/lib/ribbon-wings:/var/lib/ribbon-wings -v /var/log/ribbon-wings:/var/log/ribbon-wings
# A node that came from Wings mounts /etc/pterodactyl, /var/lib/pterodactyl and
# /var/log/pterodactyl instead; ribbon-wings reads /etc/pterodactyl/config.yml
# when there is no /etc/ribbon-wings/config.yml.
FROM alpine:3.21
ARG TARGETARCH
ARG TARGETVARIANT
RUN apk add --no-cache ca-certificates tzdata shadow
COPY dist/ /tmp/dist/
RUN set -e; case "$TARGETARCH$TARGETVARIANT" in amd64) a=x86_64;; arm64) a=aarch64;; armv7) a=armv7;; 386) a=i686;; riscv64) a=riscv64;; ppc64le) a=ppc64le;; *) echo "unsupported $TARGETARCH$TARGETVARIANT"; exit 1;; esac; \
    install -m 0755 /tmp/dist/ribbon-wings-linux-$a /usr/local/bin/ribbon-wings; rm -rf /tmp/dist
ENV RIBBON_IN_CONTAINER=1
EXPOSE 8080 2022
ENTRYPOINT ["/usr/local/bin/ribbon-wings"]
