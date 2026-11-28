// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint, type=warning, deprecated_member_use, deprecated_member_use_from_same_package
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'user.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// GENERATED CODE - DO NOT MODIFY BY HAND
// dart format off
T _$identity<T>(T value) => value;

/// @nodoc
mixin _$User {

 String get id; String get uuid; String get name; String get email; String get username; bool get isActive; int get connections; int get bytesTransferred; int get daysLeft; List<String> get activeProtocols;
/// Create a copy of User
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$UserCopyWith<User> get copyWith => _$UserCopyWithImpl<User>(this as User, _$identity);

  /// Serializes this User to a JSON map.
  Map<String, dynamic> toJson();


@override
bool operator ==(Object other) {
  final _this = this as User;
  return identical(this, other) || (other.runtimeType == runtimeType&&other is User&&(identical(other.id, _this.id) || other.id == _this.id)&&(identical(other.uuid, _this.uuid) || other.uuid == _this.uuid)&&(identical(other.name, _this.name) || other.name == _this.name)&&(identical(other.email, _this.email) || other.email == _this.email)&&(identical(other.username, _this.username) || other.username == _this.username)&&(identical(other.isActive, _this.isActive) || other.isActive == _this.isActive)&&(identical(other.connections, _this.connections) || other.connections == _this.connections)&&(identical(other.bytesTransferred, _this.bytesTransferred) || other.bytesTransferred == _this.bytesTransferred)&&(identical(other.daysLeft, _this.daysLeft) || other.daysLeft == _this.daysLeft)&&const DeepCollectionEquality().equals(other.activeProtocols, _this.activeProtocols));
}

@JsonKey(includeFromJson: false, includeToJson: false)
@override
int get hashCode {
  final _this = this as User;
  return Object.hash(runtimeType,_this.id,_this.uuid,_this.name,_this.email,_this.username,_this.isActive,_this.connections,_this.bytesTransferred,_this.daysLeft,const DeepCollectionEquality().hash(_this.activeProtocols));
}

@override
String toString() {
  final _this = this as User;
  return 'User(id: ${_this.id}, uuid: ${_this.uuid}, name: ${_this.name}, email: ${_this.email}, username: ${_this.username}, isActive: ${_this.isActive}, connections: ${_this.connections}, bytesTransferred: ${_this.bytesTransferred}, daysLeft: ${_this.daysLeft}, activeProtocols: ${_this.activeProtocols})';
}


}

/// @nodoc
abstract mixin class $UserCopyWith<$Res>  {
  factory $UserCopyWith(User value, $Res Function(User) _then) = _$UserCopyWithImpl;
@useResult
$Res call({
 String id, String uuid, String name, String email, String username, bool isActive, int connections, int bytesTransferred, int daysLeft, List<String> activeProtocols
});




}
/// @nodoc
class _$UserCopyWithImpl<$Res>
    implements $UserCopyWith<$Res> {
  _$UserCopyWithImpl(this._self, this._then);

  final User _self;
  final $Res Function(User) _then;

/// Create a copy of User
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') @override $Res call({Object? id = null,Object? uuid = null,Object? name = null,Object? email = null,Object? username = null,Object? isActive = null,Object? connections = null,Object? bytesTransferred = null,Object? daysLeft = null,Object? activeProtocols = null,}) {
  return _then(User(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,uuid: null == uuid ? _self.uuid : uuid // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,email: null == email ? _self.email : email // ignore: cast_nullable_to_non_nullable
as String,username: null == username ? _self.username : username // ignore: cast_nullable_to_non_nullable
as String,isActive: null == isActive ? _self.isActive : isActive // ignore: cast_nullable_to_non_nullable
as bool,connections: null == connections ? _self.connections : connections // ignore: cast_nullable_to_non_nullable
as int,bytesTransferred: null == bytesTransferred ? _self.bytesTransferred : bytesTransferred // ignore: cast_nullable_to_non_nullable
as int,daysLeft: null == daysLeft ? _self.daysLeft : daysLeft // ignore: cast_nullable_to_non_nullable
as int,activeProtocols: null == activeProtocols ? _self.activeProtocols : activeProtocols // ignore: cast_nullable_to_non_nullable
as List<String>,
  ));
}

}


/// Adds pattern-matching-related methods to [User].
extension UserPatterns on User {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>(TResult Function( _User value)?  $default,{required TResult orElse(),}){
final _that = this;
switch (_that) {
case _User() when $default != null:
return $default(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>(TResult Function( _User value)  $default,){
final _that = this;
switch (_that) {
case _User():
return $default(_that);case _:
  throw StateError('Unexpected subclass');

}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>(TResult? Function( _User value)?  $default,){
final _that = this;
switch (_that) {
case _User() when $default != null:
return $default(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>(TResult Function( String id,  String uuid,  String name,  String email,  String username,  bool isActive,  int connections,  int bytesTransferred,  int daysLeft,  List<String> activeProtocols)?  $default,{required TResult orElse(),}) {final _that = this;
switch (_that) {
case _User() when $default != null:
return $default(_that.id,_that.uuid,_that.name,_that.email,_that.username,_that.isActive,_that.connections,_that.bytesTransferred,_that.daysLeft,_that.activeProtocols);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>(TResult Function( String id,  String uuid,  String name,  String email,  String username,  bool isActive,  int connections,  int bytesTransferred,  int daysLeft,  List<String> activeProtocols)  $default,) {final _that = this;
switch (_that) {
case _User():
return $default(_that.id,_that.uuid,_that.name,_that.email,_that.username,_that.isActive,_that.connections,_that.bytesTransferred,_that.daysLeft,_that.activeProtocols);case _:
  throw StateError('Unexpected subclass');

}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>(TResult? Function( String id,  String uuid,  String name,  String email,  String username,  bool isActive,  int connections,  int bytesTransferred,  int daysLeft,  List<String> activeProtocols)?  $default,) {final _that = this;
switch (_that) {
case _User() when $default != null:
return $default(_that.id,_that.uuid,_that.name,_that.email,_that.username,_that.isActive,_that.connections,_that.bytesTransferred,_that.daysLeft,_that.activeProtocols);case _:
  return null;

}
}

}

/// @nodoc
@JsonSerializable()

class _User implements User {
  const _User({required this.id, required this.uuid, required this.name, required this.email, required this.username, this.isActive = false, this.connections = 0, this.bytesTransferred = 0, this.daysLeft = 0,  List<String> activeProtocols = const <String>[]}): _activeProtocols = activeProtocols;
  factory _User.fromJson(Map<String, dynamic> json) => _$UserFromJson(json);

@override final  String id;
@override final  String uuid;
@override final  String name;
@override final  String email;
@override final  String username;
@override@JsonKey() final  bool isActive;
@override@JsonKey() final  int connections;
@override@JsonKey() final  int bytesTransferred;
@override@JsonKey() final  int daysLeft;
 final  List<String> _activeProtocols;
@override@JsonKey() List<String> get activeProtocols {
  if (_activeProtocols is EqualUnmodifiableListView) return _activeProtocols;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_activeProtocols);
}


/// Create a copy of User
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
_$UserCopyWith<_User> get copyWith => __$UserCopyWithImpl<_User>(this, _$identity);

@override
Map<String, dynamic> toJson() {
  return _$UserToJson(this, );
}

@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is _User&&(identical(other.id, id) || other.id == id)&&(identical(other.uuid, uuid) || other.uuid == uuid)&&(identical(other.name, name) || other.name == name)&&(identical(other.email, email) || other.email == email)&&(identical(other.username, username) || other.username == username)&&(identical(other.isActive, isActive) || other.isActive == isActive)&&(identical(other.connections, connections) || other.connections == connections)&&(identical(other.bytesTransferred, bytesTransferred) || other.bytesTransferred == bytesTransferred)&&(identical(other.daysLeft, daysLeft) || other.daysLeft == daysLeft)&&const DeepCollectionEquality().equals(other.activeProtocols, _activeProtocols));
}

@JsonKey(includeFromJson: false, includeToJson: false)
@override
int get hashCode {
    return Object.hash(runtimeType,id,uuid,name,email,username,isActive,connections,bytesTransferred,daysLeft,const DeepCollectionEquality().hash(_activeProtocols));
}

@override
String toString() {
    return 'User(id: $id, uuid: $uuid, name: $name, email: $email, username: $username, isActive: $isActive, connections: $connections, bytesTransferred: $bytesTransferred, daysLeft: $daysLeft, activeProtocols: $activeProtocols)';
}


}

/// @nodoc
abstract mixin class _$UserCopyWith<$Res> implements $UserCopyWith<$Res> {
  factory _$UserCopyWith(_User value, $Res Function(_User) _then) = __$UserCopyWithImpl;
@override @useResult
$Res call({
 String id, String uuid, String name, String email, String username, bool isActive, int connections, int bytesTransferred, int daysLeft, List<String> activeProtocols
});




}
/// @nodoc
class __$UserCopyWithImpl<$Res>
    implements _$UserCopyWith<$Res> {
  __$UserCopyWithImpl(this._self, this._then);

  final _User _self;
  final $Res Function(_User) _then;

/// Create a copy of User
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? id = null,Object? uuid = null,Object? name = null,Object? email = null,Object? username = null,Object? isActive = null,Object? connections = null,Object? bytesTransferred = null,Object? daysLeft = null,Object? activeProtocols = null,}) {
  return _then(_User(
id: null == id ? _self.id : id // ignore: cast_nullable_to_non_nullable
as String,uuid: null == uuid ? _self.uuid : uuid // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,email: null == email ? _self.email : email // ignore: cast_nullable_to_non_nullable
as String,username: null == username ? _self.username : username // ignore: cast_nullable_to_non_nullable
as String,isActive: null == isActive ? _self.isActive : isActive // ignore: cast_nullable_to_non_nullable
as bool,connections: null == connections ? _self.connections : connections // ignore: cast_nullable_to_non_nullable
as int,bytesTransferred: null == bytesTransferred ? _self.bytesTransferred : bytesTransferred // ignore: cast_nullable_to_non_nullable
as int,daysLeft: null == daysLeft ? _self.daysLeft : daysLeft // ignore: cast_nullable_to_non_nullable
as int,activeProtocols: null == activeProtocols ? _self._activeProtocols : activeProtocols // ignore: cast_nullable_to_non_nullable
as List<String>,
  ));
}


}

// dart format on
