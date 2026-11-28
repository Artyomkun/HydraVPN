# ============================================================
#  HydraVPN - Alpine-based Dockerfile
#  Минималистичный, быстрый, безопасный
# ============================================================

# ============================================================
#  СТАДИЯ 1: Сборка Rust приложения
# ============================================================

FROM rust:1.88-alpine AS builder

# Устанавливаем зависимости для сборки
RUN apk add --no-cache musl-dev openssl-dev \
    openssl-libs-static pkgconfig \
    build-base git curl

WORKDIR /app

# Копируем зависимости для кэширования
COPY . .

# Фиксируем time-core на версии без edition2024
RUN cargo update -p time-core --precise 0.1.9

RUN cargo build --release

# ============================================================
#  СТАДИЯ 2: Финальный образ
# ============================================================

FROM alpine:3.21

# Метки
LABEL maintainer="HydraVPN"
LABEL version="1.0.0"
LABEL description="HydraVPN - Pure Rust VPN with auto-relocation"

RUN apk add --no-cache ca-certificates openssl \
    curl jq util-linux net-tools \
    tzdata bash && update-ca-certificates

RUN addgroup -g 1000 -S hydra && \
    adduser -u 1000 -S hydra -G hydra -s /bin/bash -h /opt/hydra

RUN mkdir -p /var/log/hydra /var/lib/hydra /opt/hydra/data /etc/hydra/src
RUN chown -R hydra:hydra /var/log/hydra /var/lib/hydra /opt/hydra /etc/hydra

COPY --from=builder /app/target/release/hydravpn /usr/local/bin/
COPY --from=builder /app/src/config.yaml /etc/hydra/src/config.yaml
COPY --from=builder /app/src/config.toml /etc/hydra/src/config.toml
COPY --from=builder /app/templates/ /etc/hydra/templates/

RUN chmod +x /usr/local/bin/hydravpn

COPY ./entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -f -s -o /dev/null http://localhost:8080/health || exit 1

EXPOSE 8080 9090
EXPOSE 8000-9000

USER hydra

ENTRYPOINT ["/entrypoint.sh"]
CMD ["hydravpn", "--config", "/etc/hydra/src/config.yaml"]