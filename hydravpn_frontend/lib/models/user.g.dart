// GENERATED CODE - DO NOT MODIFY BY HAND

part of 'user.dart';

// **************************************************************************
// JsonSerializableGenerator
// **************************************************************************

_$UserImpl _$$UserImplFromJson(Map<String, dynamic> json) => _$UserImpl(
  id: json['id'] as String,
  email: json['email'] as String,
  username: json['username'] as String,
  connections: (json['connections'] as num?)?.toInt() ?? 0,
  bytesTransferred: (json['bytesTransferred'] as num?)?.toInt() ?? 0,
  daysLeft: (json['daysLeft'] as num?)?.toInt() ?? 0,
  activeProtocols:
      (json['activeProtocols'] as List<dynamic>?)
          ?.map((e) => e as String)
          .toList() ??
      const [],
);

Map<String, dynamic> _$$UserImplToJson(_$UserImpl instance) =>
    <String, dynamic>{
      'id': instance.id,
      'email': instance.email,
      'username': instance.username,
      'connections': instance.connections,
      'bytesTransferred': instance.bytesTransferred,
      'daysLeft': instance.daysLeft,
      'activeProtocols': instance.activeProtocols,
    };
