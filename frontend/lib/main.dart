import 'package:flutter/material.dart';
import 'package:provider/provider.dart';

import 'providers/connection_provider.dart';
import 'screens/connect_screen.dart';
import 'screens/profile_screen.dart';
import 'screens/servers_screen.dart';
import 'services/api_service.dart';

void main() async {
  WidgetsFlutterBinding.ensureInitialized();

  runApp(HydraVPNApp());
}

class HydraVPNApp extends StatelessWidget {
  HydraVPNApp({super.key});

  final ApiService _apiService = ApiService(
    baseUrl: 'http://192.168.0.208:8081/api',
  );

  @override
  Widget build(BuildContext context) {
    return MultiProvider(
      providers: [
        Provider<ApiService>.value(value: _apiService),
        ChangeNotifierProvider<ConnectionProvider>(
          create: (context) => ConnectionProvider(
            context.read<ApiService>(),
          ),
        ),
      ],
      child: MaterialApp(
        title: 'HydraVPN',
        debugShowCheckedModeBanner: false,
        theme: ThemeData(
          useMaterial3: true,
          colorScheme: ColorScheme.fromSeed(
            seedColor: Colors.blue,
            brightness: Brightness.dark,
          ).copyWith(
            surface: const Color(0xFF0A0E27),
          ),
          scaffoldBackgroundColor: const Color(0xFF0A0E27),
          cardColor: const Color(0xFF1A1F3A),
          appBarTheme: const AppBarTheme(
            backgroundColor: Colors.transparent,
            elevation: 0,
            titleTextStyle: TextStyle(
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