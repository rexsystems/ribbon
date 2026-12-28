# Minimal yolk-style image used by tests/e2e/full_stack.py and
# tests/compat/client_e2e.py. Build it with:
#   docker build -t ribbon-wings/yolk:test tests/e2e/yolk
FROM alpine:3.20
RUN adduser -D -h /home/container container
USER container
ENV USER=container HOME=/home/container
WORKDIR /home/container
COPY --chmod=755 entrypoint.sh /entrypoint.sh
CMD ["/bin/ash", "/entrypoint.sh"]
