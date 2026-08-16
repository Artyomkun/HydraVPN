import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import 'providers/connection_provider.dart';
import 'services/api_service.dart';
import 'screens/connect_screen.dart';
import 'screens/servers_screen.dart';
import 'screens/profile_screen.dart';

void main() {
  runApp(const HydraVPNApp());
}

class HydraVPNApp extends StatelessWidget {
  const HydraVPNApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MultiProvider(
      providers: [
        Provider<ApiService>(create: (_) => ApiService()),
        ChangeNotifierProvider<ConnectionProvider>(
          create: (context) => ConnectionProvider(context.read<ApiService>()),
        ),
      ],
      child: MaterialApp(
        title: 'HydraVPN',
        theme: ThemeData.dark().copyWith(
          primaryColor: Colors.blue.shade600,
          scaffoldBackgroundColor: const Color(0xFF0A0E27),
          cardColor: const Color(0xFF1A1F3A),
          textTheme: const TextTheme(
            headlineLarge: TextStyle(color: Colors.white, fontSize: 32),
            headlineMedium: TextStyle(color: Colors.white, fontSize: 24),
            bodyLarge: TextStyle(color: Colors.white70),
            bodyMedium: TextStyle(color: Colors.white70),
          ),
          appBarTheme: AppBarTheme(
            backgroundColor: Colors.transparent,
            elevation: 0,
            titleTextStyle: const TextStyle(
              color: Colors.white,
              fontSize: 20,
              fontWeight: FontWeight.bold,
            ),
          ),
        ),
        initialRoute: '/',
        routes: {
          '/': (context) => const ConnectScreen(),
          '/servers': (context) => const ServersScreen(),
          '/profile': (context) => const ProfileScreen(),
        },
      ),
    );
  }
}