import 'dart:convert';
import 'package:http/http.dart' as http;

class ApiService {
  static const String baseUrl = 'http://192.168.0.63:8081/api';
  static const Duration timeout = Duration(seconds: 10);
  final http.Client _client;

  ApiService({http.Client? client}) : _client = client ?? http.Client();

  Future<Map<String, dynamic>> getServers() async {
    final response = await _client.get(Uri.parse('$baseUrl/servers'));
    if (response.statusCode == 200) {
      return jsonDecode(response.body);
    } else {
      throw Exception('Failed to load servers');
    }
  }

  Future<Map<String, dynamic>> connectToServer(String serverId, String protocol) async {
    try {
      final response = await _client.post(
        Uri.parse('$baseUrl/connect'),
        headers: {'Content-Type': 'application/json'},
        body: jsonEncode({
          'server_id': serverId,
          'protocol': protocol,
        }),
      ).timeout(timeout);
      
      if (response.statusCode == 200) {
        return jsonDecode(response.body);
      } else {
        throw Exception('Failed to connect: ${response.statusCode}');
      }
    } catch (e) {
      throw Exception('Connection timeout or error: $e');
    }
  }

  Future<void> disconnect() async {
    await _client.post(Uri.parse('$baseUrl/disconnect'));
  }

  Future<Map<String, dynamic>> getStats() async {
    final response = await _client.get(Uri.parse('$baseUrl/stats'));
    if (response.statusCode == 200) {
      return jsonDecode(response.body);
    } else {
      throw Exception('Failed to load stats');
    }
  }

  Future<Map<String, dynamic>> getUser() async {
    final response = await _client.get(Uri.parse('$baseUrl/user'));
    if (response.statusCode == 200) {
      return jsonDecode(response.body);
    } else {
      throw Exception('Failed to load user');
    }
  }
}