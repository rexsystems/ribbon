# Ribbon panel image, built from the static binaries the build workflow makes.
FROM alpine:3.21
ARG TARGETARCH
ARG TARGETVARIANT
RUN apk add --no-cache ca-certificates tzdata && adduser -S -h /var/lib/ribbon ribbon
COPY dist/ /tmp/dist/
RUN set -e; case "$TARGETARCH$TARGETVARIANT" in amd64) a=x86_64;; arm64) a=aarch64;; armv7) a=armv7;; 386) a=i686;; riscv64) a=riscv64;; ppc64le) a=ppc64le;; *) echo "unsupported $TARGETARCH$TARGETVARIANT"; exit 1;; esac; \
    install -m 0755 /tmp/dist/ribbon-linux-$a /usr/local/bin/ribbon; rm -rf /tmp/dist
USER ribbon
ENV RIBBON_ENV=/etc/ribbon/.env RIBBON_LISTEN=0.0.0.0:8100 RIBBON_IN_CONTAINER=1
EXPOSE 8100
ENTRYPOINT ["/usr/local/bin/ribbon"]
CMD ["serve"]
