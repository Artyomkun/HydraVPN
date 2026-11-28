import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import '../models/server.dart';
import '../providers/connection_provider.dart';
import '../services/api_service.dart';

class ServersScreen extends StatefulWidget {
  const ServersScreen({super.key});

  @override
  State<ServersScreen> createState() => _ServersScreenState();
}

class _ServersScreenState extends State<ServersScreen> {
  late Future<List<Server>> _serversFuture;

  @override
  void initState() {
    super.initState();
    _serversFuture = _loadServers();
  }

  Future<List<Server>> _loadServers() async {
    final data = await context.read<ApiService>().getServers();
    final list = data['servers'] as List<dynamic>? ?? [];
    return list
        .map((item) => Server.fromJson(item as Map<String, dynamic>))
        .toList();
  }

  void _retry() {
    setState(() {
      _serversFuture = _loadServers();
    });
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Select Server'),
        backgroundColor: Colors.transparent,
        elevation: 0,
      ),
      body: RefreshIndicator(
        onRefresh: () async => _retry(),
        child: FutureBuilder<List<Server>>(
          future: _serversFuture,
          builder: (context, snapshot) {
            if (snapshot.connectionState == ConnectionState.waiting) {
              return const Center(child: CircularProgressIndicator());
            }

            if (snapshot.hasError) {
              return ListView(
                children: [
                  const SizedBox(height: 80),
                  Icon(Icons.cloud_off,
                      size: 64, color: Colors.red.shade400),
                  const SizedBox(height: 16),
                  Center(
                    child: Text(
                      'Failed to load servers',
                      style: TextStyle(
                        fontSize: 16,
                        color: Colors.grey.shade400,
                      ),
                    ),
                  ),
                  const SizedBox(height: 8),
                  Center(
                    child: Text(
                      '${snapshot.error}',
                      textAlign: TextAlign.center,
                      style:
                          TextStyle(fontSize: 12, color: Colors.grey.shade600),
                    ),
                  ),
                  const SizedBox(height: 24),
                  Center(
                    child: ElevatedButton.icon(
                      onPressed: _retry,
                      icon: const Icon(Icons.refresh),
                      label: const Text('Retry'),
                    ),
                  ),
                ],
              );
            }

            final servers = snapshot.data ?? [];
            if (servers.isEmpty) {
              return ListView(
                children: [
                  const SizedBox(height: 120),
                  Icon(Icons.dns, size: 64, color: Colors.grey.shade600),
                  const SizedBox(height: 16),
                  const Center(child: Text('No servers available')),
                ],
              );
            }

            return ListView.builder(
              padding: const EdgeInsets.all(16),
              itemCount: servers.length,
              itemBuilder: (context, index) =>
                  _buildServerCard(context, servers[index]),
            );
          },
        ),
      ),
    );
  }

  Widget _buildServerCard(BuildContext context, Server server) {
    final connectionProvider = context.watch<ConnectionProvider>();
    final isSelected =
        connectionProvider.currentServerId != null &&
            connectionProvider.currentServerId == server.id;

    return Card(
      margin: const EdgeInsets.only(bottom: 12),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(16),
        side: isSelected
            ? BorderSide(color: Colors.green.shade600, width: 2)
            : BorderSide.none,
      ),
      child: ListTile(
        contentPadding: const EdgeInsets.all(16),
        leading: CircleAvatar(
          backgroundColor: server.isActive
              ? Colors.blue.shade100
              : Colors.grey.shade700,
          child: Text(
            server.country.substring(0, 2),
            style: TextStyle(
              color: server.isActive ? Colors.blue.shade800 : Colors.white54,
              fontWeight: FontWeight.bold,
            ),
          ),
        ),
        title: Text(
          server.name,
          style: const TextStyle(fontWeight: FontWeight.bold),
        ),
        subtitle: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('${server.city} • ${server.address}:${server.port}'),
            const SizedBox(height: 4),
            Row(
              children: [
                Icon(Icons.speed, size: 16, color: Colors.green.shade600),
                const SizedBox(width: 4),
                Text('${server.ping} ms'),
                const SizedBox(width: 16),
                Icon(Icons.traffic, size: 16, color: Colors.orange.shade600),
                const SizedBox(width: 4),
                Text('${server.load}%'),
                if (!server.isActive) ...[
                  const SizedBox(width: 16),
                  Icon(Icons.power_off,
                      size: 16, color: Colors.red.shade400),
                  const SizedBox(width: 4),
                  Text('offline'),
                ],
              ],
            ),
          ],
        ),
        trailing: Chip(
          label: Text(
            server.protocols.join(', '),
            style: const TextStyle(fontSize: 12),
          ),
          backgroundColor: Colors.purple.shade100,
        ),
        onTap: server.isActive
            ? () => _showProtocolDialog(context, server)
            : null,
      ),
    );
  }

  void _showProtocolDialog(BuildContext context, Server server) {
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Connect to ${server.name}'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Text('Select protocol:'),
            const SizedBox(height: 16),
            ...server.protocols.map((protocol) => ListTile(
                  title: Text(protocol),
                  trailing: const Icon(Icons.arrow_forward_ios),
                  onTap: () {
                    Navigator.pop(context);
                    context
                        .read<ConnectionProvider>()
                        .connect(server, protocol);
                  },
                )),
          ],
        ),
      ),
    );
  }
}
