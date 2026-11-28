import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import '../providers/connection_provider.dart';

class ConnectScreen extends StatelessWidget {
  const ConnectScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: Stack(
        children: [
          Center(
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                // Logo
                Container(
                  width: 120,
                  height: 120,
                  decoration: BoxDecoration(
                    gradient: LinearGradient(
                      colors: [Colors.blue.shade600, Colors.purple.shade600],
                      begin: Alignment.topLeft,
                      end: Alignment.bottomRight,
                    ),
                    borderRadius: BorderRadius.circular(30),
                  ),
                  child: const Icon(
                    Icons.vpn_lock,
                    size: 60,
                    color: Colors.white,
                  ),
                ),
                const SizedBox(height: 40),
                const Text(
                  'HydraVPN',
                  style: TextStyle(
                    fontSize: 32,
                    fontWeight: FontWeight.bold,
                    color: Colors.white,
                  ),
                ),
                const SizedBox(height: 10),
                Text(
                  'Secure VPN Connection',
                  style: TextStyle(
                    fontSize: 16,
                    color: Colors.grey.shade400,
                  ),
                ),
                const SizedBox(height: 60),
                // Connect button
                Consumer<ConnectionProvider>(
                  builder: (context, connectionProvider, child) {
                    final isConnected = connectionProvider.isConnected;

                    return GestureDetector(
                      onTap: () {
                        if (isConnected) {
                          connectionProvider.disconnect();
                        } else if (!connectionProvider.isConnecting) {
                          Navigator.pushNamed(context, '/servers');
                        }
                      },
                      child: AnimatedContainer(
                        duration: const Duration(milliseconds: 300),
                        width: 200,
                        height: 200,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: isConnected
                              ? Colors.red.shade600
                              : Colors.green.shade600,
                          boxShadow: [
                            BoxShadow(
                              color: (isConnected ? Colors.red : Colors.green)
                                  .withValues(alpha: 0.4),
                              blurRadius: 30,
                              spreadRadius: 10,
                            ),
                          ],
                        ),
                        child: Icon(
                          isConnected
                              ? Icons.stop
                              : connectionProvider.isConnecting
                                  ? Icons.sync
                                  : Icons.play_arrow,
                          size: 80,
                          color: Colors.white,
                        ),
                      ),
                    );
                  },
                ),
                const SizedBox(height: 40),
                Consumer<ConnectionProvider>(
                  builder: (context, connectionProvider, child) {
                    return Text(
                      connectionProvider.statusText,
                      style: TextStyle(
                        fontSize: 18,
                        color: Colors.grey.shade300,
                        fontWeight: FontWeight.w500,
                      ),
                    );
                  },
                ),
              ],
            ),
          ),
          Positioned(
            top: 48,
            right: 16,
            child: IconButton(
              icon: const Icon(Icons.person_outline,
                  size: 28, color: Colors.white70),
              tooltip: 'Profile',
              onPressed: () => Navigator.pushNamed(context, '/profile'),
            ),
          ),
        ],
      ),
    );
  }
}