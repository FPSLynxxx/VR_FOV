# Stage 1: Build clean production Hugo frontend
FROM node:22-alpine AS frontend-builder
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci
COPY hugo.toml tsconfig.json ./
COPY assets ./assets
COPY content ./content
COPY layouts ./layouts
RUN npx hugo --minify --environment production --cleanDestinationDir --destination /out/frontend

# Stage 2: Build static Go + pure-Go SQLite binary (no CGO)
FROM golang:1.24-alpine AS go-builder
WORKDIR /src/server
COPY server/go.mod ./
COPY server/*.go ./
RUN go mod tidy && \
    CGO_ENABLED=0 go test -v ./... && \
    CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" -o /out/vr-fov-server .

# Stage 3: Minimal hardened non-root runtime
FROM alpine:3.21
RUN apk add --no-cache ca-certificates tzdata && \
    adduser -D -H -u 10001 appuser && \
    mkdir -p /data /srv/frontend && \
    chown -R 10001:10001 /data

COPY --from=go-builder /out/vr-fov-server /usr/local/bin/vr-fov-server
COPY --from=frontend-builder /out/frontend /srv/frontend

USER 10001:10001
ENV LISTEN_ADDR=":8080" \
    DATABASE_PATH="/data/vr_fov.db" \
    STATIC_DIR="/srv/frontend" \
    MAX_BODY_BYTES="8192" \
    RATE_LIMIT_MAX="10" \
    RATE_LIMIT_WINDOW_SEC="3600" \
    TRUST_PROXY="true"

EXPOSE 8080
VOLUME ["/data"]
ENTRYPOINT ["/usr/local/bin/vr-fov-server"]
