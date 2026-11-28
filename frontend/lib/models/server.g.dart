// GENERATED CODE - DO NOT MODIFY BY HAND

part of 'server.dart';

// **************************************************************************
// JsonSerializableGenerator
// **************************************************************************

_Server _$ServerFromJson(Map<String, dynamic> json) => _Server(
  id: json['id'] as String,
  name: json['name'] as String,
  address: json['address'] as String,
  port: (json['port'] as num).toInt(),
  country: json['country'] as String,
  city: json['city'] as String,
  uuid: json['uuid'] as String,
  isActive: json['isActive'] as bool? ?? false,
  ping: (json['ping'] as num?)?.toInt() ?? 0,
  load: (json['load'] as num?)?.toInt() ?? 0,
  protocols:
      (json['protocols'] as List<dynamic>?)?.map((e) => e as String).toList() ??
      const [],
);

Map<String, dynamic> _$ServerToJson(_Server instance) => <String, dynamic>{
  'id': instance.id,
  'name': instance.name,
  'address': instance.address,
  'port': instance.port,
  'country': instance.country,
  'city': instance.city,
  'uuid': instance.uuid,
  'isActive': instance.isActive,
  'ping': instance.ping,
  'load': instance.load,
  'protocols': instance.protocols,
};
