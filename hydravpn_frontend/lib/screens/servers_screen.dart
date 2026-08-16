import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import '../models/server.dart';
import '../providers/connection_provider.dart';

class ServersScreen extends StatelessWidget {
  const ServersScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Select Server'),
        backgroundColor: Colors.transparent,
        elevation: 0,
      ),
      body: ListView.builder(
        padding: const EdgeInsets.all(16),
        itemCount: _mockServers.length,
        itemBuilder: (context, index) {
          final server = _mockServers[index];
          return Card(
            margin: const EdgeInsets.only(bottom: 12),
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(16),
            ),
            child: ListTile(
              contentPadding: const EdgeInsets.all(16),
              leading: CircleAvatar(
                backgroundColor: Colors.blue.shade100,
                child: Text(
                  server.country.substring(0, 2),
                  style: TextStyle(
                    color: Colors.blue.shade800,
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
              onTap: () {
                _showProtocolDialog(context, server);
              },
            ),
          );
        },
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
                context.read<ConnectionProvider>().connect(server.id, protocol);
                Navigator.pop(context);
              },
            )),
          ],
        ),
      ),
    );
  }

  // Mock data
  static List<Server> get _mockServers => [
    Server(
      id: '1',
      name: 'US East',
      address: '192.168.1.10',
      port: 443,
      country: 'USA',
      city: 'New York',
      ping: 45,
      load: 23,
      protocols: ['VLESS', 'Shadowsocks', 'Trojan'],
    ),
    Server(
      id: '2',
      name: 'EU West',
      address: '10.0.0.5',
      port: 8443,
      country: 'Germany',
      city: 'Frankfurt',
      ping: 120,
      load: 45,
      protocols: ['VLESS', 'WireGuard', 'Hysteria2'],
    ),
    Server(
      id: '3',
      name: 'Asia Pacific',
      address: '172.16.0.20',
      port: 8080,
      country: 'Japan',
      city: 'Tokyo',
      ping: 180,
      load: 12,
      protocols: ['VLESS', 'Shadowsocks'],
    ),
  ];
}