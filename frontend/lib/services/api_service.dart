import 'dart:convert';
import 'package:http/http.dart' as http;
import 'package:flutter/foundation.dart';

class ApiException implements Exception {
  final String message;
  final int? statusCode;
  ApiException(this.message, {this.statusCode});

  @override
  String toString() => 'ApiException: $message (status: $statusCode)';
}

class ApiService {
  final String baseUrl;
  static const Duration _timeout = Duration(seconds: 10);
  final http.Client _client;

  ApiService({
    required this.baseUrl,
    http.Client? client,
  }) : _client = client ?? http.Client();

  Map<String, dynamic> _parseJson(http.Response response) {
    if (response.body.isEmpty) {
      throw ApiException('Empty response body', statusCode: response.statusCode);
    }
    try {
      return jsonDecode(response.body) as Map<String, dynamic>;
    } catch (e) {
      throw ApiException('Invalid JSON: $e', statusCode: response.statusCode);
    }
  }

  void _checkStatus(http.Response response) {
    if (response.statusCode < 200 || response.statusCode >= 300) {
      throw ApiException(
        'HTTP ${response.statusCode}: ${response.reasonPhrase ?? "Unknown error"}',
        statusCode: response.statusCode,
      );
    }
  }

  Future<Map<String, dynamic>> getServers() async {
    final response = await _client.get(Uri.parse('$baseUrl/servers')).timeout(_timeout);
    _checkStatus(response);
    return _parseJson(response);
  }

  Future<Map<String, dynamic>> connectToServer(
      String serverId,
      String protocol
  ) async {
    try {
      final response = await _client.post(Uri.parse('$baseUrl/connect'), headers: {'Content-Type': 'application/json'}, body: jsonEncode({'server_id': serverId, 'protocol': protocol})).timeout(_timeout);

      _checkStatus(response);
      return _parseJson(response);
    } on ApiException {
      rethrow;
    } catch (e) {
      debugPrint('connectToServer failed: $e');
      throw ApiException('Connection failed: $e');
    }
  }

  Future<void> disconnect() async {
    try {
      final response = await _client.post(Uri.parse('$baseUrl/disconnect')).timeout(_timeout);
      _checkStatus(response);
    } catch (e) {
      debugPrint('disconnect failed: $e');
    }
  }

  Future<Map<String, dynamic>> getStats() async {
    final response = await _client.get(Uri.parse('$baseUrl/stats')).timeout(_timeout);
    _checkStatus(response);
    return _parseJson(response);
  }

  Future<Map<String, dynamic>> getUser() async {
    final response = await _client.get(Uri.parse('$baseUrl/user')).timeout(_timeout);
    _checkStatus(response);
    return _parseJson(response);
  }

  void dispose() {
    _client.close();
  }
}