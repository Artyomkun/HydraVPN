import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../models/server.dart';
import '../services/api_service.dart';

enum VpnPhase { disconnected, connecting, connected, disconnecting, error }

class ConnectionProvider extends ChangeNotifier {
  ConnectionProvider(this._apiService);

  final ApiService _apiService;
  static const MethodChannel _channel = MethodChannel('hydravpn/platform');

  VpnPhase _phase = VpnPhase.disconnected;
  String _statusText = 'Disconnected';
  Server? _currentServer;
  String? _currentProtocol;
  String? _lastError;
  int _bytesUp = 0;
  int _bytesDown = 0;
  Timer? _pollTimer;

  bool _disposed = false;

  bool get isConnected => _phase == VpnPhase.connected;
  bool get isConnecting => _phase == VpnPhase.connecting;
  bool get isDisconnecting => _phase == VpnPhase.disconnecting;
  VpnPhase get phase => _phase;
  String get statusText => _statusText;
  String? get currentServerId => _currentServer?.id;
  Server? get currentServer => _currentServer;
  String? get currentProtocol => _currentProtocol;
  String? get lastError => _lastError;
  int get bytesUp => _bytesUp;
  int get bytesDown => _bytesDown;

  Future<void> connect(Server server, String protocol) async {
    if (_phase == VpnPhase.connecting || _phase == VpnPhase.connected) return;

    _lastError = null;
    _phase = VpnPhase.connecting;
    _currentServer = server;
    _currentProtocol = protocol;
    _statusText = 'Connecting…';
    _notify();

    try {
      final granted = await _channel.invokeMethod<bool>('prepareVpn');
      if (granted != true) {
        throw Exception('VPN permission denied');
      }
      await _channel.invokeMethod('connectVpn', {
        'apiHost': server.address,
        'apiPort': 8082,
      });

      _phase = VpnPhase.connected;
      _statusText = 'Connected • ${protocol.toUpperCase()}';
      _notify();

      _startPolling();
    } catch (e) {
      _phase = VpnPhase.error;
      _lastError = e.toString();
      _statusText = 'Connection failed';
      _stopPolling();
      _notify();
    }
  }

  Future<void> disconnect() async {
    if (_phase == VpnPhase.disconnected) return;

    _phase = VpnPhase.disconnecting;
    _statusText = 'Disconnecting…';
    _notify();

    try {
      await _channel.invokeMethod('disconnectVpn');
    } catch (e) {
      _lastError = e.toString();
      debugPrint('Disconnect failed: $e');
    }

    _phase = VpnPhase.disconnected;
    _statusText = 'Disconnected';
    _currentServer = null;
    _currentProtocol = null;
    _stopPolling();
    _notify();
  }

  void _startPolling() {
    _pollTimer ??= Timer.periodic(const Duration(seconds: 2), (_) => _poll());
  }

  void _stopPolling() {
    _pollTimer?.cancel();
    _pollTimer = null;
  }

  void _poll() async {
    if (_disposed) return;

    try {
      final stats = await _apiService.getStats();
      _bytesUp = (stats['bytesUp'] as num?)?.toInt() ?? 0;
      _bytesDown = (stats['bytesDown'] as num?)?.toInt() ?? 0;
      _notify();
    } catch (e) {
      debugPrint('Poll error: $e');
    }
  }

  void _notify() {
    if (!_disposed) {
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _stopPolling();
    super.dispose();
  }
}
