// GENERATED CODE - DO NOT MODIFY BY HAND

part of 'user.dart';

// **************************************************************************
// JsonSerializableGenerator
// **************************************************************************

_User _$UserFromJson(Map<String, dynamic> json) => _User(
  id: json['id'] as String,
  uuid: json['uuid'] as String,
  name: json['name'] as String,
  email: json['email'] as String,
  username: json['username'] as String,
  isActive: json['isActive'] as bool? ?? false,
  connections: (json['connections'] as num?)?.toInt() ?? 0,
  bytesTransferred: (json['bytesTransferred'] as num?)?.toInt() ?? 0,
  daysLeft: (json['daysLeft'] as num?)?.toInt() ?? 0,
  activeProtocols:
      (json['activeProtocols'] as List<dynamic>?)
          ?.map((e) => e as String)
          .toList() ??
      const <String>[],
);

Map<String, dynamic> _$UserToJson(_User instance) => <String, dynamic>{
  'id': instance.id,
  'uuid': instance.uuid,
  'name': instance.name,
  'email': instance.email,
  'username': instance.username,
  'isActive': instance.isActive,
  'connections': instance.connections,
  'bytesTransferred': instance.bytesTransferred,
  'daysLeft': instance.daysLeft,
  'activeProtocols': instance.activeProtocols,
};
