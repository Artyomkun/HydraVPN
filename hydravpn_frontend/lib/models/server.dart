import 'package:freezed_annotation/freezed_annotation.dart';

part 'server.freezed.dart';
part 'server.g.dart';

@freezed
class Server with _$Server {
  const factory Server({
    required String id,
    required String name,
    required String address,
    required int port,
    required String country,
    required String city,
    @Default(false) bool isActive,
    @Default(0) int ping,
    @Default(0) int load,
    @Default([]) List<String> protocols,
  }) = _Server;

  factory Server.fromJson(Map<String, dynamic> json) => _$ServerFromJson(json);
}