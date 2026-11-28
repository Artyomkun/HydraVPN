import 'package:freezed_annotation/freezed_annotation.dart';

part 'user.freezed.dart';
part 'user.g.dart';

@freezed
abstract class User with _$User {
  const factory User({
    required String id,
    required String uuid,
    required String name,
    required String email,
    required String username,
    @Default(false) bool isActive,
    @Default(0) int connections,
    @Default(0) int bytesTransferred,
    @Default(0) int daysLeft,
    @Default(<String>[]) List<String> activeProtocols,
  }) = _User;

  factory User.fromJson(Map<String, dynamic> json) => _$UserFromJson(json);
}