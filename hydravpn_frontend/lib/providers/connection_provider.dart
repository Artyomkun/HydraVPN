import 'package:flutter/foundation.dart';
import '../services/api_service.dart';

class ConnectionProvider extends ChangeNotifier {
  final ApiService _apiService;
  bool _isConnected = false;
  String _statusText = 'Disconnected';
  String? _currentServerId;

  ConnectionProvider(this._apiService);

  bool get isConnected => _isConnected;
  String get statusText => _statusText;
  String? get currentServerId => _currentServerId;

  Future<void> connect(String serverId, String protocol) async {
    try {
      _statusText = 'Connecting...';
      notifyListeners();

      await _apiService.connectToServer(serverId, protocol);
      
      _isConnected = true;
      _currentServerId = serverId;
      _statusText = 'Connected';
      notifyListeners();
    } catch (e) {
      _statusText = 'Connection failed: $e';
      notifyListeners();
    }
  }

  Future<void> disconnect() async {
    try {
      await _apiService.disconnect();
      _isConnected = false;
      _currentServerId = null;
      _statusText = 'Disconnected';
      notifyListeners();
    } catch (e) {
      _statusText = 'Disconnect failed: $e';
      notifyListeners();
    }
  }
}