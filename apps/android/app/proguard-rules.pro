# Keep UniFFI / JNA bindings intact during R8 shrinking
-keep class uniffi.weave_ffi.** { *; }
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure { *; }
