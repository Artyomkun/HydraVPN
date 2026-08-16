// GENERATED CODE - DO NOT MODIFY BY HAND

part of 'server.dart';

// **************************************************************************
// JsonSerializableGenerator
// **************************************************************************

_$ServerImpl _$$ServerImplFromJson(Map<String, dynamic> json) => _$ServerImpl(
  id: json['id'] as String,
  name: json['name'] as String,
  address: json['address'] as String,
  port: (json['port'] as num).toInt(),
  country: json['country'] as String,
  city: json['city'] as String,
  isActive: json['isActive'] as bool? ?? false,
  ping: (json['ping'] as num?)?.toInt() ?? 0,
  load: (json['load'] as num?)?.toInt() ?? 0,
  protocols:
      (json['protocols'] as List<dynamic>?)?.map((e) => e as String).toList() ??
      const [],
);

Map<String, dynamic> _$$ServerImplToJson(_$ServerImpl instance) =>
    <String, dynamic>{
      'id': instance.id,
      'name': instance.name,
      'address': instance.address,
      'port': instance.port,
      'country': instance.country,
      'city': instance.city,
      'isActive': instance.isActive,
      'ping': instance.ping,
      'load': instance.load,
      'protocols': instance.protocols,
    };
