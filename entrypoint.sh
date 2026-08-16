#!/bin/bash
# ============================================================
#  HydraVPN Entrypoint v2.0
#  Alpine-совместимый, с автогенерацией и самовосстановлением
# ============================================================

set -e

# ============================================================
#  Цвета для красивого вывода
# ============================================================

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
NC='\033[0m' # No Color

# ============================================================
#  Функции логирования
# ============================================================

log_info() {
    echo -e "${GREEN}[INFO]${NC} $1"
}

log_warn() {
    echo -e "${YELLOW}[WARN]${NC} $1"
}

log_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

log_step() {
    echo -e "${CYAN}▶${NC} $1"
}

log_success() {
    echo -e "${GREEN}✅${NC} $1"
}

log_header() {
    echo ""
    echo -e "${BLUE}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
    echo -e "${BLUE}  $1${NC}"
    echo -e "${BLUE}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${NC}"
}

# ============================================================
#  Конфигурация
# ============================================================

CONFIG_DIR="/etc/hydra"
DATA_DIR="/var/lib/hydra"
LOG_DIR="/var/log/hydra"
CONFIG_FILE="${CONFIG_DIR}/config.generated.toml"
PID_FILE="/var/run/hydra.pid"
LOCK_FILE="/var/run/hydra.lock"

REAL_NODES=${REAL_NODES:-2}
DECOY_MULTIPLIER=${DECOY_MULTIPLIER:-5}
BASE_PORT=${BASE_PORT:-8443}
DECOY_BASE_PORT=${DECOY_BASE_PORT:-8450}
PORT_RANGE_START=${PORT_RANGE_START:-8000}
PORT_RANGE_END=${PORT_RANGE_END:-9000}
MAX_CONNECTIONS=${MAX_CONNECTIONS:-15000}
HEALTH_CHECK_INTERVAL=${HEALTH_CHECK_INTERVAL:-30}
RELOCATION_ENABLED=${RELOCATION_ENABLED:-true}

# ============================================================
#  Инициализация
# ============================================================

init_directories() {
    log_step "Creating directories..."
    mkdir -p "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" "${CONFIG_DIR}/templates"
    chown -R hydra:hydra "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" 2>/dev/null || true
    log_success "Directories created"
}

# ============================================================
#  Генерация UUID
# ============================================================

generate_uuid() {
    if command -v uuidgen &> /dev/null; then
        uuidgen
    else
        cat /proc/sys/kernel/random/uuid 2>/dev/null || echo "00000000-0000-0000-0000-000000000000"
    fi
}

# ============================================================
#  Проверка подключений
# ============================================================

check_connections() {
    local port=$1
    local timeout=${2:-2}
    
    if command -v nc &> /dev/null; then
        nc -z -w "$timeout" localhost "$port" 2>/dev/null
        return $?
    elif command -v curl &> /dev/null; then
        curl -s -o /dev/null --connect-timeout "$timeout" "http://localhost:$port" 2>/dev/null
        return $?
    else
        # Fallback: проверяем через /proc
        ss -tuln | grep -q ":$port " 2>/dev/null
        return $?
    fi
}

check_all_connections() {
    local total=0
    local active=0
    
    for port in $(seq 8443 8459); do
        if check_connections "$port" 1; then
            ((active++))
        fi
        ((total++))
    done
    
    echo "$active $total"
}

# ============================================================
#  Генерация конфига
# ============================================================

generate_config() {
    log_header "Generating HydraVPN Configuration"
    
    # Проверяем, есть ли живые подключения
    local conn_check=$(check_all_connections)
    local active_conns=$(echo "$conn_check" | awk '{print $1}')
    local total_conns=$(echo "$conn_check" | awk '{print $2}')
    
    if [ "$active_conns" -gt 0 ]; then
        log_info "Found $active_conns active connections, keeping existing config"
        return 0
    fi
    
    log_info "No active connections found, generating fresh config..."
    
    # Генерация реальных узлов
    log_step "Generating real nodes..."
    REAL_UUIDS=()
    for i in $(seq 1 "$REAL_NODES"); do
        UUID=$(generate_uuid)
        REAL_UUIDS+=("$UUID")
        log_info "   REAL_NODE_$i: $UUID"
    done
    
    # Генерация ложных узлов
    local DECOY_COUNT=$((REAL_NODES * DECOY_MULTIPLIER))
    log_step "Generating decoy nodes (${DECOY_COUNT}x)..."
    DECOY_UUIDS=()
    for i in $(seq 1 "$DECOY_COUNT"); do
        UUID=$(generate_uuid)
        DECOY_UUIDS+=("$UUID")
        if [ $((i % 10)) -eq 0 ]; then
            log_info "   Generated $i/$DECOY_COUNT decoys"
        fi
    done
    log_info "   Generated $DECOY_COUNT decoy nodes"
    
    # Формирование конфига
    log_step "Building configuration file..."
    
    cat > "$CONFIG_FILE" << EOF
# ============================================================
#  HydraVPN - Dynamic Configuration
#  Generated: $(date -u '+%Y-%m-%d %H:%M:%S UTC')
#  Version: 2.0.0
# ============================================================

version = "2.0.0"

[api]
port = 8080
host = "0.0.0.0"
enable_cors = true

[performance]
max_connections = $MAX_CONNECTIONS
max_proxies = 50
connection_timeout = 60
keep_alive = 120
tcp_nodelay = true
tcp_fastopen = true
backlog = 4096

[relocation]
enabled = $RELOCATION_ENABLED
max_per_minute = 10
min_lifetime = 60
kill_threshold = 3
cooldown = 30
max_attempts = 5

[relocation.port_range]
start = $PORT_RANGE_START
end = $PORT_RANGE_END

[relocation.ws_paths]
paths = ["/decoy", "/fake", "/shadow", "/mask", "/ghost", "/phantom", "/invisible", "/stealth"]

address_strategy = "random"

[security]
rate_limit = 100
tls_enabled = false

[logging]
level = "info"
file = "$LOG_DIR/hydra.log"

EOF

    # Добавляем реальные узлы
    for i in "${!REAL_UUIDS[@]}"; do
        PORT=$((BASE_PORT + i))
        cat >> "$CONFIG_FILE" << EOF

[[nodes]]
id = "${REAL_UUIDS[$i]}"
type = "real"
address = "0.0.0.0"
port = $PORT
uuid = "${REAL_UUIDS[$i]}"
flow = "xtls-rprx-vision"
tls = false
ws_path = ""
priority = $((i + 1))
EOF
    done

    # Добавляем ложные узлы
    WS_PATHS=("/decoy" "/fake" "/shadow" "/mask" "/ghost" "/phantom" "/invisible" "/stealth")
    for i in "${!DECOY_UUIDS[@]}"; do
        PORT=$((DECOY_BASE_PORT + i))
        WS_PATH=${WS_PATHS[$((i % ${#WS_PATHS[@]}))]}
        
        cat >> "$CONFIG_FILE" << EOF

[[nodes]]
id = "${DECOY_UUIDS[$i]}"
type = "decoy"
address = "0.0.0.0"
port = $PORT
uuid = "${DECOY_UUIDS[$i]}"
flow = "none"
tls = false
ws_path = "$WS_PATH"
priority = 0
EOF
    done

    chown hydra:hydra "$CONFIG_FILE" 2>/dev/null || true
    
    log_success "Configuration generated: ${#REAL_UUIDS[@]} real, ${#DECOY_UUIDS[@]} decoy nodes"
    log_info "Config saved to: $CONFIG_FILE"
}

# ============================================================
#  Health Check в фоне
# ============================================================

start_health_check() {
    log_step "Starting health check daemon..."
    
    (
        while true; do
            sleep "$HEALTH_CHECK_INTERVAL"
            
            # Проверяем, жив ли процесс
            if [ -f "$PID_FILE" ]; then
                PID=$(cat "$PID_FILE")
                if ! kill -0 "$PID" 2>/dev/null; then
                    log_error "Process $PID is dead, regenerating config..."
                    generate_config
                    # Перезапускаем процесс через exec
                    exec /usr/local/bin/hydravpn --config "$CONFIG_FILE" "$@"
                fi
            fi
            
            # Проверяем активные подключения
            ACTIVE=$(ss -tun | grep -c ESTAB 2>/dev/null || echo 0)
            if [ "$ACTIVE" -eq 0 ] && [ -f "$CONFIG_FILE" ]; then
                log_warn "No active connections, checking health..."
                # Если нет подключений, но конфиг старше 1 часа - регенерируем
                if [ -f "$CONFIG_FILE" ]; then
                    FILE_AGE=$(($(date +%s) - $(stat -c %Y "$CONFIG_FILE" 2>/dev/null || echo 0)))
                    if [ "$FILE_AGE" -gt 3600 ]; then
                        log_warn "Config is old (${FILE_AGE}s), regenerating..."
                        generate_config
                        # Отправляем сигнал перезагрузки
                        if [ -f "$PID_FILE" ]; then
                            kill -HUP "$(cat "$PID_FILE")" 2>/dev/null || true
                        fi
                    fi
                fi
            fi
        done
    ) &
    
    log_success "Health check daemon started (interval: ${HEALTH_CHECK_INTERVAL}s)"
}

# ============================================================
#  Обработка сигналов
# ============================================================

trap 'log_info "Received SIGTERM, shutting down..."; exit 0' TERM
trap 'log_info "Received SIGHUP, reloading config..."; generate_config; exit 0' HUP

# ============================================================
#  Основная функция
# ============================================================

main() {
    log_header "HydraVPN - Alpine Edition"
    log_info "Starting at $(date -u '+%Y-%m-%d %H:%M:%S UTC')"
    
    # Инициализация
    init_directories
    
    # Генерация конфига
    generate_config
    
    # Проверка бинарника
    if [ ! -f "/usr/local/bin/hydravpn" ]; then
        log_error "hydravpn binary not found!"
        exit 1
    fi
    
    # Запуск health check в фоне
    start_health_check "$@"
    
    # Запуск основного процесса
    log_header "Starting HydraVPN"
    log_info "Config: $CONFIG_FILE"
    log_info "Data: $DATA_DIR"
    log_info "Logs: $LOG_DIR"
    log_info "Max connections: $MAX_CONNECTIONS"
    echo ""
    
    # Запись PID
    echo $$ > "$PID_FILE"
    
    # Запуск с exec (перехватывает сигналы)
    exec /usr/local/bin/hydravpn --config "$CONFIG_FILE" "$@"
}

# ============================================================
#  Запуск
# ============================================================

main "$@"