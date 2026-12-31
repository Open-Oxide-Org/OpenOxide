# syntax=docker/dockerfile:1
# Build from the repository root (this crate is a workspace member):
#   docker build -f crates/push_relay/Dockerfile -t openoxide-push-relay .
FROM rust:1.101-alpine AS build
RUN apk add --no-cache musl-dev build-base
WORKDIR /app
COPY . .
RUN cargo build --release --locked -p push_relay && cp target/release/push_relay /push_relay

FROM alpine:3.22
RUN apk add --no-cache ca-certificates
COPY --from=build /push_relay /usr/local/bin/push_relay
USER nobody
EXPOSE 8787
HEALTHCHECK CMD wget -q -O /dev/null http://127.0.0.1:8787/health || exit 1
ENTRYPOINT ["push_relay"]
