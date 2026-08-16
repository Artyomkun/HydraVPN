#!/bin/bash
# HydraVPN Startup Script for Linux

echo "🐍 Starting HydraVPN..."

# Kill any existing instances
pkill -f "hydravpn" 2>/dev/null || true
pkill -f "hydravpn_frontend" 2>/dev/null || true
sleep 2

# Start Rust backend in background
echo "🚀 Starting backend..."
cd /mnt/c/Project/HydraVPN
cargo run --bin hydravpn > /tmp/hydravpn_backend.log 2>&1 &
BACKEND_PID=$!

# Wait for backend to start
sleep 5

# Check if backend is running
if ! kill -0 $BACKEND_PID 2>/dev/null; then
    echo "❌ Backend failed to start. Check /tmp/hydravpn_backend.log"
    exit 1
fi

# Start Flutter frontend in background
echo "🖥️  Starting frontend..."
cd /mnt/c/Project/HydraVPN/hydravpn_frontend
flutter run -d linux > /tmp/hydravpn_frontend.log 2>&1 &
FRONTEND_PID=$!

echo "✅ HydraVPN started!"
echo "   Backend PID: $BACKEND_PID (log: /tmp/hydravpn_backend.log)"
echo "   Frontend PID: $FRONTEND_PID (log: /tmp/hydravpn_frontend.log)"

# Wait for both processes
wait $BACKEND_PID $FRONTEND_PID
