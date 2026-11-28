#!/bin/bash
echo "🐍 Starting HydraVPN..."

pkill -f "hydravpn" 2>/dev/null || true
pkill -f "hydravpn_frontend" 2>/dev/null || true
sleep 2

echo "🚀 Starting backend..."
cd /mnt/c/Project/HydraVPN
cargo run --bin hydravpn > /tmp/hydravpn_backend.log 2>&1 &
BACKEND_PID=$!

sleep 5

if ! kill -0 $BACKEND_PID 2>/dev/null; then
    echo "❌ Backend failed to start. Check /tmp/hydravpn_backend.log"
    exit 1
fi

echo "🖥️  Starting frontend..."
cd /mnt/c/Project/HydraVPN/hydravpn_frontend
flutter run -d linux > /tmp/hydravpn_frontend.log 2>&1 &
FRONTEND_PID=$!

echo "✅ HydraVPN started!"
echo "   Backend PID: $BACKEND_PID (log: /tmp/hydravpn_backend.log)"
echo "   Frontend PID: $FRONTEND_PID (log: /tmp/hydravpn_frontend.log)"

wait $BACKEND_PID $FRONTEND_PID
