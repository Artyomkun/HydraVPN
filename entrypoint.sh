#!/bin/bash
set -e

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
NC='\033[0m'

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

CONFIG_DIR="/etc/hydra"
DATA_DIR="/var/lib/hydra"
LOG_DIR="/var/log/hydra"
CONFIG_FILE="${CONFIG_DIR}/config.generated.toml"
PID_FILE="${DATA_DIR}/hydra.pid"
LOCK_FILE="${DATA_DIR}/hydra.lock"

REAL_NODES=${REAL_NODES:-2}
DECOY_MULTIPLIER=${DECOY_MULTIPLIER:-5}
BASE_PORT=${BASE_PORT:-8443}
DECOY_BASE_PORT=${DECOY_BASE_PORT:-8450}
PORT_RANGE_START=${PORT_RANGE_START:-8000}
PORT_RANGE_END=${PORT_RANGE_END:-9000}
MAX_CONNECTIONS=${MAX_CONNECTIONS:-15000}
HEALTH_CHECK_INTERVAL=${HEALTH_CHECK_INTERVAL:-30}
RELOCATION_ENABLED=${RELOCATION_ENABLED:-true}

init_directories() {
    log_step "Creating directories..."
    mkdir -p "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" "${CONFIG_DIR}/templates"
    chown -R hydra:hydra "$CONFIG_DIR" "$DATA_DIR" "$LOG_DIR" 2>/dev/null || true
    log_success "Directories created"
}

generate_uuid() {
    if command -v uuidgen &> /dev/null; then
        uuidgen
    else
        cat /proc/sys/kernel/random/uuid 2>/dev/null || echo "00000000-0000-0000-0000-000000000000"
    fi
}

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

generate_config() {
    log_header "Generating HydraVPN Configuration"
    local conn_check=$(check_all_connections)
    local active_conns=$(echo "$conn_check" | awk '{print $1}')
    local total_conns=$(echo "$conn_check" | awk '{print $2}')
    
    if [ -f "$CONFIG_FILE" ] && [ "$active_conns" -gt 0 ]; then
        log_info "Found $active_conns active connections, keeping existing config"
        return 0
    fi
    
    log_info "No active connections found, generating fresh config..."
    log_step "Generating real nodes..."
    REAL_UUIDS=()
    for i in $(seq 1 "$REAL_NODES"); do
        UUID=$(generate_uuid)
        REAL_UUIDS+=("$UUID")
        log_info "   REAL_NODE_$i: $UUID"
    done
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
    log_step "Building configuration file: ${CONFIG_FILE}"

    # Build TOML config content
    {
        echo "version = \"1.0\""
        echo ""
        echo "[api]"
        echo "port = 8080"
        echo "host = \"0.0.0.0\""
        echo "enable_cors = true"
        echo ""
        echo "[performance]"
        echo "max_connections = ${MAX_CONNECTIONS}"
        echo "max_proxies = ${MAX_CONNECTIONS}"
        echo "connection_timeout = 300"
        echo "keep_alive = 60"
        echo "tcp_nodelay = true"
        echo "tcp_fastopen = true"
        echo "backlog = 4096"
        echo ""
        echo "[relocation]"
        echo "enabled = ${RELOCATION_ENABLED}"
        echo "max_per_minute = 10"
        echo "min_lifetime = 60"
        echo "kill_threshold = 5"
        echo "cooldown = 30"
        echo "max_attempts = 3"
        echo "ws_paths = [\"/ws\", \"/websocket\"]"
        echo "address_strategy = \"round-robin\""
        echo ""
        echo "[relocation.port_range]"
        echo "start = 10000"
        echo "end = 20000"
        echo ""
        echo "[security]"
        echo "rate_limit = 1000"
        echo "ip_blacklist = []"
        echo "tls_enabled = false"
        echo "cert_path = \"\""
        echo "key_path = \"\""
        echo ""
        echo "[logging]"
        echo "level = \"info\""
        echo "file = \"hydravpn.log\""
        echo "max_size = 10485760"
        echo "max_files = 5"
        echo ""
        echo "[wireguard]"

        # Real wireguard users
        for i in "${!REAL_UUIDS[@]}"; do
            local PORT=$((BASE_PORT + i))
            local UUID="${REAL_UUIDS[$i]}"
            echo "[[wireguard.users]]"
            echo "id = \"real-${UUID}\""
            echo "public_key = \"a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90\""
            echo "private_key = \"1a2b3c4d5e6f7081920a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60\""
            echo "allowed_ips = [\"10.0.0.${i}/32\"]"
            echo "endpoint = null"
            echo "is_decoy = false"
        done

        # Decoy wireguard users
        WS_PATHS=("/decoy" "/fake" "/shadow" "/mask" "/ghost" "/phantom" "/invisible" "/stealth")
        for i in "${!DECOY_UUIDS[@]}"; do
            local PORT=$((DECOY_BASE_PORT + i))
            local UUID="${DECOY_UUIDS[$i]}"
            local WS_PATH=${WS_PATHS[$((i % ${#WS_PATHS[@]}))]}
            echo "[[wireguard.users]]"
            echo "id = \"decoy-${UUID}\""
            echo "public_key = \"deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef\""
            echo "private_key = \"cafebabecafebabecafebabecafebabecafebabecafebabecafebabecafebabe\""
            echo "allowed_ips = [\"10.0.0.100/32\"]"
            echo "endpoint = null"
            echo "is_decoy = true"
            log_info "   DECOY_NODE_$i: $PORT $WS_PATH"
        done
    } > "$CONFIG_FILE"

    chown hydra:hydra "$CONFIG_FILE" 2>/dev/null || true
    chmod 644 "$CONFIG_FILE" 2>/dev/null || true

    log_success "Configuration generated: ${#REAL_UUIDS[@]} real, ${#DECOY_UUIDS[@]} decoy nodes"
    log_info "Config saved to: $CONFIG_FILE"
}

start_health_check() {
    log_step "Starting health check daemon..."
    
    (
        while true; do
            sleep "$HEALTH_CHECK_INTERVAL"
            if [ -f "$PID_FILE" ]; then
                PID=$(cat "$PID_FILE")
                if ! kill -0 "$PID" 2>/dev/null; then
                    log_error "Process $PID is dead, regenerating config..."
                    generate_config
                    exec /usr/local/bin/hydravpn --config "$CONFIG_FILE" "$@"
                fi
            fi
            ACTIVE=$(ss -tun | grep -c ESTAB 2>/dev/null || echo 0)
            if [ "$ACTIVE" -eq 0 ] && [ -f "$CONFIG_FILE" ]; then
                log_warn "No active connections, checking health..."
                if [ -f "$CONFIG_FILE" ]; then
                    FILE_AGE=$(($(date +%s) - $(stat -c %Y "$CONFIG_FILE" 2>/dev/null || echo 0)))
                    if [ "$FILE_AGE" -gt 3600 ]; then
                        log_warn "Config is old (${FILE_AGE}s), regenerating..."
                        generate_config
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

trap 'log_info "Received SIGTERM, shutting down..."; exit 0' TERM
trap 'log_info "Received SIGHUP, reloading config..."; generate_config; exit 0' HUP

main() {
    log_header "HydraVPN - Alpine Edition"
    log_info "Starting at $(date -u '+%Y-%m-%d %H:%M:%S UTC')"
    init_directories
    generate_config
    if [ ! -f "/usr/local/bin/hydravpn" ]; then
        log_error "hydravpn binary not found!"
        exit 1
    fi
    start_health_check "$@"
    log_header "Starting HydraVPN"
    log_info "Config: $CONFIG_FILE"
    log_info "Data: $DATA_DIR"
    log_info "Logs: $LOG_DIR"
    log_info "Max connections: $MAX_CONNECTIONS"
    echo $$ > "$PID_FILE"
    exec /usr/local/bin/hydravpn --config "$CONFIG_FILE" "$@"
}

main "$@"